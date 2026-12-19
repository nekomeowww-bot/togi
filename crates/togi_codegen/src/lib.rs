//! JavaScript code generation: HIR → oxc AST → printed JS with a source map.
//!
//! The `emit_js` query is the only emission path. It refuses to emit while
//! the module has any diagnostic (syntax errors included), so an
//! `Unsupported` HIR node can never reach output: unsupported constructs are
//! errors, not wrong code. Output contains no helper functions (ADR-0014)
//! and no host paths (ADR-0033): the source map names the package-relative
//! `.tg` path from the `SourceFile` input. All CST spans come from the HIR
//! source maps, never from the position-free HIR itself.
//!
//! Three codegen concerns shape this file:
//!
//! * **Flattening.** `if`/blocks/`unsafe` in value position cannot be a
//!   JavaScript expression, so they are flattened into statements assigning
//!   a fresh temporary (`let _t0; if (c) { _t0 = a } …`), threaded through
//!   a statement sink. A two-branch `if` whose parts are pure expressions
//!   becomes `?:` instead. `.try`/`?` there write their result straight
//!   to the caller's temporary instead of chaining through their own,
//!   and a branch that is a single `if` prints as `else if`. Temporaries
//!   are `_t0`, `_t1`, …, skipping every name the user wrote anywhere
//!   in the module.
//! * **Renaming.** JavaScript forbids redeclaring a `let` in one scope, but
//!   togi `let` shadows (`let x = 1` then `let x = x + 1`). Codegen tracks
//!   scopes mirroring the JS blocks it emits and renames later same-scope
//!   bindings deterministically (`x`, then `x$1`, …), rewriting every
//!   reference through the scope stack.
//! * **Number spelling.** Numbers are oxc `NumericLiteral`s, and oxc's
//!   JavaScript printer prints the `f64`, not the source spelling
//!   (`1_000` → `1e3`, `0xFF` → `255`). The value is the same; keeping the
//!   spelling is not worth a non-literal AST node.
//! * **Async.** `.await` lowers to an oxc `AwaitExpression` evaluated in
//!   whatever statement sink is current, so an await inside `.try` stays
//!   inside the `try` block and catches the rejection (ADR-0013). A
//!   `fn` or closure whose own body (not nested closures) contains an
//!   await is emitted `async`; top-level awaits stay top-level.
//! * **Self-tail-calls.** A non-`async` top-level or local `fn` (methods
//!   included) with a tail-position self-call, simple identifier
//!   parameters the body never captures in a closure, and no `handle`
//!   or `.try` around the call is emitted as a `_tco: while (true)`
//!   loop: each tail self-call evaluates its arguments into
//!   temporaries, assigns them to the parameters, and `continue`s the
//!   labelled loop (user `break`/`continue` still target their own
//!   loops), so deep tail recursion cannot overflow the stack. Any
//!   other function emits exactly as before.
//! * **Effects.** `fn` operations emit by evidence passing (ADR-0007):
//!   a function whose row contains a handled (non-native) effect or an
//!   effect variable takes a trailing `$h` handlers parameter — an
//!   object keyed by effect name, each value an object of operation
//!   functions — performing `log(x)` emits `$h.Log.log(x)`, a call to
//!   an effectful callee passes the current `$h`, and `handle` builds
//!   `{ ...$h, Log: { log: (message) => … } }` in a block (clause
//!   bodies run with the outer evidence). Closures defined where
//!   evidence is in scope capture that variable lexically instead of
//!   taking a parameter, so a closure handed to JavaScript keeps its
//!   handlers (ADR-0016); closures defined with no evidence in scope
//!   take the parameter. No runtime helpers (ADR-0014). The intended
//!   `.d.ts` shape (emission is out of scope here): the trailing
//!   parameter declared as
//!   `handlers: { Log: { log(message: string): void } }`.

use std::{
  collections::{BTreeMap, BTreeSet},
  fmt::Write as _,
  path::{Path, PathBuf},
};

use oxc_allocator::{Allocator, ArenaVec, GetAllocator};
use oxc_ast::{
  ast::{
    Argument,
    ArrayExpressionElement,
    ArrowFunctionBody,
    AssignmentOperator,
    AssignmentTarget,
    BinaryOperator,
    BindingPattern,
    Declaration,
    ExportDefaultDeclarationKind,
    ExportSpecifier,
    Expression,
    ForStatementInit,
    ForStatementLeft,
    FormalParameter,
    FormalParameterKind,
    FormalParameters,
    FunctionBody,
    FunctionType,
    IdentifierName,
    IdentifierReference,
    ImportDeclarationSpecifier,
    ImportOrExportKind,
    LabelIdentifier,
    LogicalOperator,
    MemberExpression,
    ModuleDeclaration,
    ModuleExportName,
    ObjectPropertyKind,
    PropertyKey,
    SimpleAssignmentTarget,
    SpreadElement,
    Statement,
    TemplateElement,
    TemplateElementValue,
    UnaryOperator,
    UpdateOperator,
    VariableDeclarationKind,
  },
  builder::AstBuilder,
};
use oxc_codegen::{Codegen, CodegenOptions, IndentChar};
use oxc_span::{SPAN, SourceType, Span};
use togi_db::{Db, Diagnostic, Package, SourceFile};
use togi_hir::{
  self,
  ArrayPatternElement,
  BinaryOp,
  Body,
  BodySourceMap,
  CallArg,
  ConstructorKind,
  ConstructorTarget,
  Expr,
  ExprId,
  ForIterable,
  IfCondition,
  Item,
  JsxAttribute,
  JsxTag,
  LiteralPattern,
  MatchArm,
  ModuleItemTreeSourceMap,
  NeverKind,
  NumberConstant,
  Param,
  Pattern,
  PatternId,
  RecordField,
  ResolvedExpr,
  ResolvedPattern,
  Statement as HirStatement,
  UnaryOp,
};
use togi_syntax::TextRange;

/// The result of emitting one module.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct EmitOutput {
  /// The JavaScript source, or `None` when the module has diagnostics.
  pub code: Option<String>,
  /// The source map JSON, present exactly when `code` is.
  pub source_map: Option<String>,
}

/// The `togi/unsupported` diagnostics for effect code codegen still
/// cannot emit: performing, valuing or handling a `ctl` operation
/// (ADR-0016). `fn` operations and `handle` emit by evidence passing
/// (ADR-0007, see the module docs), so they produce no diagnostics
/// here; emission refuses while any of these exist.
#[salsa::tracked(returns(clone), no_eq)]
pub fn effect_codegen_diagnostics(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
) -> Vec<Diagnostic> {
  let tree = togi_hir::module_item_tree(db, file);
  let mut diagnostics = Vec::new();
  for item in &tree.items {
    if !matches!(
      item,
      Item::Function(_) | Item::TopLevel(_) | Item::ExportDefault(_)
    ) {
      continue;
    }
    let types = togi_types::infer_body(db, package, file, item.id());
    if types.effect_uses.is_empty() {
      continue;
    }
    let with = togi_hir::function_body_with_source_map(db, file, item.id());
    for (expr, message) in &types.effect_uses {
      let range = with
        .source_map
        .expr_ranges
        .get(expr.index())
        .copied()
        .unwrap_or_else(|| togi_syntax::TextRange::empty(togi_syntax::TextSize::from(0)));
      diagnostics.push(Diagnostic::unsupported(message.clone(), range));
    }
  }
  diagnostics
}

/// The return-value refinement guards of `body` (ADR-0029).
fn return_refinements(body: &Body) -> Vec<togi_hir::RefinementGuard> {
  body
    .refinements
    .iter()
    .filter(|guard| guard.target == togi_hir::RefinementTarget::Return)
    .cloned()
    .collect()
}

/// The JSX runtime import source for a source file (ADR-0018):
/// `compilerOptions.jsxImportSource` of the nearest `tsconfig.json`
/// walking up from the file's directory, defaulting to `react`.
fn jsx_import_source_for(from_path: &str) -> String {
  let path = PathBuf::from(from_path);
  let mut dir = path
    .parent()
    .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
  loop {
    let candidate = dir.join("tsconfig.json");
    if candidate.is_file() {
      if let Ok(text) = std::fs::read_to_string(&candidate)
        && let Some(source) = extract_jsx_import_source(&text)
      {
        let source = source.trim_end_matches('/');
        if !source.is_empty() {
          return source.to_owned();
        }
      }
      // The nearest `tsconfig.json` is authoritative, even when it
      // sets no `jsxImportSource`.
      break;
    }
    match dir.parent() {
      Some(parent) if parent != dir => {
        dir = parent.to_path_buf();
      },
      _ => break,
    }
    if dir.as_os_str().is_empty() {
      dir = PathBuf::from(".");
    }
    // A relative walk ends at the current directory.
    if dir == Path::new(".") {
      let candidate = dir.join("tsconfig.json");
      if candidate.is_file()
        && let Ok(text) = std::fs::read_to_string(&candidate)
        && let Some(source) = extract_jsx_import_source(&text)
        && !source.trim_end_matches('/').is_empty()
      {
        return source.trim_end_matches('/').to_owned();
      }
      break;
    }
  }
  "react".to_owned()
}

/// Extracts `compilerOptions.jsxImportSource` from `tsconfig.json`
/// text, tolerating `//` and `/* … */` comments and trailing commas
/// (JSONC). Returns `None` when the key is absent or malformed.
fn extract_jsx_import_source(text: &str) -> Option<String> {
  let cleaned = strip_json_comments(text);
  let key_at = cleaned.find("\"jsxImportSource\"")?;
  let rest = &cleaned[key_at + "\"jsxImportSource\"".len() ..];
  let colon = rest.find(':')?;
  let mut chars = rest[colon + 1 ..].chars();
  // Skip whitespace to the opening quote of the value.
  let mut quote = chars.next()?;
  while quote.is_whitespace() {
    quote = chars.next()?;
  }
  if quote != '"' {
    return None;
  }
  let mut value = String::new();
  while let Some(ch) = chars.next() {
    match ch {
      '"' => return Some(value),
      '\\' => match chars.next()? {
        'n' => value.push('\n'),
        't' => value.push('\t'),
        'r' => value.push('\r'),
        'u' => {
          let hex: String = chars.by_ref().take(4).collect();
          value.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
        },
        other => value.push(other),
      },
      _ => value.push(ch),
    }
  }
  None
}

/// Removes `//` and `/* … */` comments outside string literals.
fn strip_json_comments(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  let mut chars = text.chars().peekable();
  let mut in_string = false;
  while let Some(ch) = chars.next() {
    if in_string {
      out.push(ch);
      if ch == '\\' {
        if let Some(escaped) = chars.next() {
          out.push(escaped);
        }
      } else if ch == '"' {
        in_string = false;
      }
      continue;
    }
    match ch {
      '"' => {
        in_string = true;
        out.push(ch);
      },
      '/' if chars.peek() == Some(&'/') => {
        for skipped in chars.by_ref().take_while(|c| *c != '\n') {
          let _ = skipped;
        }
        out.push('\n');
      },
      '/' if chars.peek() == Some(&'*') => {
        chars.next();
        let mut previous = '\0';
        for skipped in chars.by_ref() {
          if previous == '*' && skipped == '/' {
            break;
          }
          previous = skipped;
        }
        out.push(' ');
      },
      _ => out.push(ch),
    }
  }
  out
}

/// Emits a module's JavaScript (and source map) from its HIR.
///
/// Returns no code while `togi_types::module_diagnostics` contains an
/// error for the file (syntax, lifting, resolution and type
/// diagnostics; warnings such as unreachable arms do not stop it).
#[allow(
  clippy::too_many_lines,
  reason = "the gate checks plus the per-item emission dispatch in one query"
)]
#[salsa::tracked(returns(clone))]
pub fn emit_js(db: &dyn Db, package: Package, file: SourceFile) -> EmitOutput {
  emit_js_inner(db, package, file, false)
}

/// Emits a module's JavaScript in test mode (ADR-0032): `#[test]`
/// functions are emitted as exported `$test_<name>` functions instead
/// of being omitted, so `togi test` can run them.
#[salsa::tracked(returns(clone))]
pub fn emit_js_test(db: &dyn Db, package: Package, file: SourceFile) -> EmitOutput {
  emit_js_inner(db, package, file, true)
}

#[allow(
  clippy::too_many_lines,
  reason = "the gate checks plus the per-item emission dispatch in one query"
)]
#[allow(
  clippy::format_push_string,
  reason = "assembling derived-function import lines"
)]
fn emit_js_inner(db: &dyn Db, package: Package, file: SourceFile, test_mode: bool) -> EmitOutput {
  if togi_types::module_diagnostics(db, package, file)
    .iter()
    .any(|diagnostic| !diagnostic.is_warning())
  {
    return EmitOutput::default();
  }
  if !effect_codegen_diagnostics(db, package, file).is_empty() {
    return EmitOutput::default();
  }
  let allocator = Allocator::default();
  let builder = AstBuilder::new(&allocator);
  let source_owned = file.text(db).to_owned();
  let source_text = builder.allocator().alloc_str(&source_owned);

  let tree = togi_hir::module_item_tree_with_source_map(db, file);
  let all_user_names = collect_user_names(db, file, &tree.tree);
  let final_module_scope = final_module_scope(db, package, file, &tree.tree, &all_user_names);
  let mut emitter = Emitter {
    builder,
    temp_counter: 0,
    scopes: vec![seed_module_scope(&tree.tree, &all_user_names)],
    jsx_helper: jsx_helper_name("_jsx", &all_user_names),
    jsxs_helper: jsx_helper_name("_jsxs", &all_user_names),
    fragment_helper: jsx_helper_name("_Fragment", &all_user_names),
    all_user_names,
    final_module_scope,
    package,
    from_path: file.path(db).to_owned(),
    used_names: collect_used_names(db, package, file, &tree.tree),
    expr_resolved: BTreeMap::new(),
    pattern_resolved: BTreeMap::new(),
    exhaustive_matches: BTreeSet::new(),
    propagates: BTreeMap::new(),
    intrinsic_calls: BTreeMap::new(),
    some_payloads: BTreeMap::new(),
    decode_calls: BTreeMap::new(),
    decode_helpers: Vec::new(),
    expr_types: BTreeMap::new(),
    pattern_types: BTreeMap::new(),
    method_calls: BTreeMap::new(),
    method_values: BTreeMap::new(),
    method_imports: BTreeMap::new(),
    decode_temps: BTreeMap::new(),
    guard_paths: BTreeMap::new(),
    guard_depth: 0,
    evidence: None,
    in_gen: false,
    ctl_effect_decls: BTreeSet::new(),
    tco: None,
    callee: None,
    handle_effects: BTreeMap::new(),
    ctl_handle_effects: BTreeMap::new(),
    operation_arities: BTreeMap::new(),
    jsx_used: false,
    jsxs_used: false,
    fragment_used: false,
    normalize_option_return: false,
    ensures: Vec::new(),
    refinement_returns: Vec::new(),
    jsx_import_source: jsx_import_source_for(file.path(db)),
    contract_fn_name: String::new(),
    test_mode,
    eq_shapes: BTreeMap::new(),
  };

  let mut statements: Vec<Statement<'_>> = Vec::new();
  for item in &tree.tree.items {
    match item {
      Item::Function(fn_item) => {
        // `#[test]` functions are omitted from normal emission
        // (ADR-0032) and emitted as `$test_<name>` in test mode.
        if fn_item.is_test && !test_mode {
          continue;
        }
        // A `fn` body resolves against the final module scope (it sees
        // every top-level `let`, per resolution), not the sequential one.
        let saved = std::mem::replace(&mut emitter.scopes[0], emitter.final_module_scope.clone());
        emitter.set_resolved(db, file, fn_item.id);
        let with = togi_hir::function_body_with_source_map(db, file, fn_item.id);
        let fn_row = togi_types::fn_effect_row(db, package, file, fn_item.id);
        let needs_evidence = row_needs_evidence(&fn_row);
        // A function whose residual row contains a `ctl` effect emits
        // as a generator (ADR-0016); one that merely handles `ctl`
        // internally has no such effect left and stays plain.
        let is_gen = row_has_ctl_effect(db, package, &fn_row);
        // ADR-0015: an exported function returning a top-level
        // `Option<T>` normalises `null` to `undefined` on return.
        let saved_normalize = emitter.normalize_option_return;
        let listed = tree.tree.items.iter().any(|item| {
          matches!(item, Item::ExportNamed(named)
          if named.source.is_none()
            && named.specifiers.iter().any(|s| {
              s.name == fn_item.name || s.name == fn_item.js_name()
            }))
        });
        emitter.normalize_option_return = (fn_item.is_exported_value(&tree.tree) || listed)
          && togi_types::fn_return_type(db, package, file, fn_item.id)
            .is_some_and(|ty| ty.option_inner().is_some());
        let statement = emitter.lower_function(
          fn_item,
          &tree.tree,
          &with.body,
          &with.source_map,
          &tree.source_map,
          needs_evidence,
          is_gen,
        );
        emitter.normalize_option_return = saved_normalize;
        emitter.scopes[0] = saved;
        statements.push(statement);
      },
      Item::TopLevel(top_level) => {
        emitter.set_resolved(db, file, top_level.id);
        let with = togi_hir::function_body_with_source_map(db, file, top_level.id);
        for stmt in &with.body.statements {
          emitter.lower_statement_into(&with.body, &with.source_map, stmt, &mut statements);
        }
      },
      Item::Import(import_item) => {
        if let Some(statement) = emitter.lower_import(db, import_item, &tree.source_map) {
          statements.push(statement);
        }
      },
      Item::ExportNamed(named) => {
        if let Some(statement) = emitter.lower_export_named(db, named, &tree.tree, &tree.source_map)
        {
          statements.push(statement);
        }
      },
      Item::ExportAll(all) => {
        if let Some(statement) = emitter.lower_export_all(all, &tree.source_map) {
          statements.push(statement);
        }
      },
      Item::ExportDefault(default_item) => {
        emitter.set_resolved(db, file, default_item.id);
        let with = togi_hir::function_body_with_source_map(db, file, default_item.id);
        statements.extend(emitter.lower_export_default(
          default_item,
          &with.body,
          &with.source_map,
          &tree.source_map,
        ));
      },
      // Type declarations are erased from JavaScript.
      Item::Struct(_)
      | Item::Enum(_)
      | Item::TypeAlias(_)
      | Item::Effect(_)
      | Item::EffectAlias(_)
      | Item::Unsupported(_) => {},
    }
  }

  // The JSX runtime import (only the helpers actually used) and
  // cross-module method references become imports ahead of the
  // module's own statements.
  let mut imports: Vec<Statement<'_>> = Vec::new();
  if let Some(statement) = emitter.jsx_import_statement() {
    imports.push(statement);
  }
  for (module, names) in &emitter.method_imports {
    imports.push(emitter.method_import_statement(module, names));
  }
  imports.extend(statements);
  let mut output = print_program(
    &emitter.builder,
    imports,
    source_text,
    source_owned.len(),
    file.path(db),
  );
  // Derived `#[derive(...)]` functions (ADR-0009) are synthesized
  // per declared type as `Type$encode` / `Type$decode` /
  // `Type$inspect` and appended to the module (cross-module
  // references become imports at the top).
  if let Some(code) = output.code.as_mut() {
    let (derived, derived_imports) = derived_functions(db, package, file, &tree.tree);
    if !derived.is_empty() {
      let mut prefix = String::new();
      for (module, names) in &derived_imports {
        let specifier =
          togi_hir::rewrite_specifier(&relative_method_specifier(file.path(db), module));
        let members: Vec<String> = names.iter().cloned().collect();
        prefix.push_str(&format!(
          "import {{ {} }} from '{}';\n",
          members.join(", "),
          specifier.replace('\\', "\\\\").replace('\'', "\\'")
        ));
      }
      let marker = "//# sourceMappingURL=";
      let body = code.rfind(marker).map_or_else(
        || format!("{code}{derived}"),
        |at| format!("{}{}{}", &code[.. at], derived, &code[at ..]),
      );
      *code = format!("{prefix}{body}");
    }
    // Synthetic `decode::<T>(…)` helpers (ADR-0009): one function per
    // distinct pinned type, its body the codec generator's output,
    // appended like the derived functions; cross-module derived
    // decoders they call become imports at the top.
    if !emitter.decode_helpers.is_empty() {
      let current = file.path(db).to_owned();
      let mut helper_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
      let mut helpers = String::new();
      for (name, ty) in &emitter.decode_helpers {
        let label = ty.to_string();
        let code_expr = decode_expr(
          db,
          package,
          ty,
          "raw",
          &label,
          &current,
          &mut helper_imports,
        );
        helpers.push_str(&format!(
          "function {name}(raw) {{\n  return {code_expr};\n}}\n"
        ));
      }
      let mut prefix = String::new();
      for (module, names) in &helper_imports {
        let specifier =
          togi_hir::rewrite_specifier(&relative_method_specifier(file.path(db), module));
        let members: Vec<String> = names.iter().cloned().collect();
        prefix.push_str(&format!(
          "import {{ {} }} from '{}';\n",
          members.join(", "),
          specifier.replace('\\', "\\\\").replace('\'', "\\'")
        ));
      }
      let marker = "//# sourceMappingURL=";
      let body = code.rfind(marker).map_or_else(
        || format!("{code}{helpers}"),
        |at| format!("{}{}{}", &code[.. at], helpers, &code[at ..]),
      );
      *code = format!("{prefix}{body}");
    }
    // Hoist every static `Symbol.for('togi.none:N')` marker into one
    // cached `const` per depth at the top of the module (ADR-0015).
    *code = cache_none_symbols(code, &emitter.all_user_names);
  }
  output
}

/// Replaces every static `Symbol.for('togi.none:<n>')` in `code` with
/// a module-level `const _togi_none_<n>` declared once after the
/// import block (depths ascending), so a marker is interned once per
/// module instead of at every construction, match and equality site
/// (ADR-0015). The dynamic `Symbol.for('togi.none:' + …)` form (an
/// unbounded depth) is left inline. No-op when no static marker
/// appears.
fn cache_none_symbols(code: &str, all_user_names: &BTreeSet<String>) -> String {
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
  // The first prefix (in a deterministic `$`-suffix ladder) whose
  // constants collide with no user-written name.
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
      // `end` is the closing quote; the needle's site ends at `')`.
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
  // Insert after the leading import block (the module's own imports
  // plus any prefixed method/derived/helper imports).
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

/// Every nominal declaration `ty` mentions, transitively (depth-capped
/// against cyclic shapes).
fn collect_nominals(ty: &togi_types::Type, out: &mut Vec<togi_types::DeclKey>, depth: usize) {
  if depth > 64 {
    return;
  }
  match ty.data() {
    togi_types::TypeData::Nominal { decl, args, .. } => {
      out.push(decl.clone());
      for arg in args {
        collect_nominals(arg, out, depth + 1);
      }
    },
    togi_types::TypeData::Array(elem)
    | togi_types::TypeData::Set(elem)
    | togi_types::TypeData::Promise(elem) => collect_nominals(elem, out, depth + 1),
    togi_types::TypeData::Map(key, value) => {
      collect_nominals(key, out, depth + 1);
      collect_nominals(value, out, depth + 1);
    },
    togi_types::TypeData::Tuple(elems) =>
      for elem in elems {
        collect_nominals(elem, out, depth + 1);
      },
    togi_types::TypeData::Function { params, ret, .. } => {
      for param in params {
        collect_nominals(param, out, depth + 1);
      }
      collect_nominals(ret, out, depth + 1);
    },
    togi_types::TypeData::Record { fields, .. } =>
      for (_, field_ty) in fields {
        collect_nominals(field_ty, out, depth + 1);
      },
    togi_types::TypeData::Union(members) =>
      for member in members {
        collect_nominals(member, out, depth + 1);
      },
    _ => {},
  }
}

/// The `#[derive(...)]` flags of the declaration `decl`, if it is a
/// `struct`/`enum` in the package.
fn decl_derives(
  db: &dyn Db,
  package: Package,
  decl: &togi_types::DeclKey,
) -> Option<togi_hir::DeriveFlags> {
  let file = togi_db::package_file(db, package, decl.module.clone())?;
  let tree = togi_hir::module_item_tree(db, file);
  tree.items.iter().find_map(|item| match item {
    Item::Struct(item) if item.name == decl.name => Some(item.derives),
    Item::Enum(item) if item.name == decl.name => Some(item.derives),
    _ => None,
  })
}

/// `ty` with each generic parameter of a declaration replaced by the
/// corresponding type argument (matched by parameter name, falling
/// back to position), recursively. Used to instantiate
/// `#[derive(Eq)]` field types at a use site.
fn substitute_type_params(
  ty: &togi_types::Type,
  params: &[String],
  args: &[togi_types::Type],
  depth: usize,
) -> togi_types::Type {
  use togi_types::TypeData;
  if depth > 64 {
    return ty.clone();
  }
  let inner = |t: &togi_types::Type| substitute_type_params(t, params, args, depth + 1);
  match ty.data() {
    TypeData::Param { index, name, .. } => {
      let by_name = params.iter().position(|param| param == name);
      let by_index = usize::try_from(*index).ok().filter(|i| *i < params.len());
      by_name
        .or(by_index)
        .and_then(|position| args.get(position))
        .cloned()
        .unwrap_or_else(|| ty.clone())
    },
    TypeData::Array(elem) => togi_types::Type::array(inner(elem)),
    TypeData::Set(elem) => togi_types::Type::set(inner(elem)),
    TypeData::Promise(elem) => togi_types::Type::promise(inner(elem)),
    TypeData::Map(key, value) => togi_types::Type::map(inner(key), inner(value)),
    TypeData::Tuple(elems) => togi_types::Type::tuple(elems.iter().map(inner).collect()),
    TypeData::Nominal {
      decl,
      args: nominal_args,
      ..
    } => togi_types::Type::nominal(decl.clone(), nominal_args.iter().map(inner).collect()),
    TypeData::Record { fields, tail } => togi_types::Type::new(TypeData::Record {
      fields: fields
        .iter()
        .map(|(name, field_ty)| (name.clone(), inner(field_ty)))
        .collect(),
      tail: *tail,
    }),
    TypeData::Union(members) =>
      togi_types::Type::new(TypeData::Union(members.iter().map(inner).collect())),
    TypeData::Function {
      params: fn_params,
      ret,
      effects,
    } => togi_types::Type::new(TypeData::Function {
      params: fn_params.iter().map(inner).collect(),
      ret: Box::new(inner(ret)),
      effects: effects.clone(),
    }),
    _ => ty.clone(),
  }
}

/// The [`EqShape`] of `decl` when it derives `Eq` (ADR-0009).
fn eq_shape_of(db: &dyn Db, package: Package, decl: &togi_types::DeclKey) -> Option<EqShape> {
  let file = togi_db::package_file(db, package, decl.module.clone())?;
  let tree = togi_hir::module_item_tree(db, file);
  for item in &tree.items {
    match item {
      Item::Struct(item) if item.name == decl.name && item.derives.eq => {
        let fields = togi_types::struct_fields(db, package, file, item.id);
        let shape_fields = fields
          .fields
          .iter()
          .map(|field| (field.name.clone().unwrap_or_default(), field.ty.clone()))
          .collect();
        return Some(EqShape::Struct {
          generic_params: item.generic_params.clone(),
          fields: shape_fields,
        });
      },
      Item::Enum(item) if item.name == decl.name && item.derives.eq => {
        let variants = togi_types::enum_variants(db, package, file, item.id);
        let shape_variants = variants
          .variants
          .iter()
          .map(|variant| {
            (
              variant.name.clone(),
              variant
                .fields
                .iter()
                .map(|field| {
                  (
                    field.name.clone().unwrap_or_else(|| "value".to_owned()),
                    field.ty.clone(),
                  )
                })
                .collect(),
            )
          })
          .collect();
        return Some(EqShape::Enum {
          generic_params: item.generic_params.clone(),
          tag: variants.tag,
          variants: shape_variants,
        });
      },
      _ => {},
    }
  }
  None
}

/// A single-quoted JavaScript string literal for `text`.
fn js_sq(text: &str) -> String {
  let mut out = String::from("'");
  for ch in text.chars() {
    match ch {
      '\\' => out.push_str("\\\\"),
      '\'' => out.push_str("\\'"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      other => out.push(other),
    }
  }
  out.push('\'');
  out
}

/// The object-literal key spelling for `name`: bare when it is a valid
/// identifier, a string literal otherwise.
fn js_key(name: &str) -> String {
  if is_valid_ident(name) {
    name.to_owned()
  } else {
    js_sq(name)
  }
}

/// Registers (when cross-module) and returns the JavaScript name of a
/// derived function `kind` on `decl` (`Type$encode`, …).
fn derived_js_name(
  decl: &togi_types::DeclKey,
  kind: &str,
  current: &str,
  imports: &mut BTreeMap<String, BTreeSet<String>>,
) -> String {
  let js_name = format!("{}${kind}", decl.name);
  if decl.module != current {
    imports
      .entry(decl.module.clone())
      .or_default()
      .insert(js_name.clone());
  }
  js_name
}

/// Whether `decl` derives the trait `kind` (`encode`/`decode`/`inspect`).
fn decl_derives_kind(
  db: &dyn Db,
  package: Package,
  decl: &togi_types::DeclKey,
  kind: &str,
) -> bool {
  decl_derives(db, package, decl).is_some_and(|flags| match kind {
    "encode" => flags.encode,
    "decode" => flags.decode,
    "inspect" => flags.inspect,
    _ => false,
  })
}

/// The JSON-safe encoding of an `Option<T>` payload inside a tagged
/// `{ some: … }` wrapper (ADR-0015): `()` becomes `null` (its runtime
/// `undefined` would vanish from JSON), everything else defers to
/// [`encode_expr`] (which maps a nested `None` to `null` and recurses
/// for deeper nesting).
fn encode_tagged_inner(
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
fn encode_expr(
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
        let access = format!("{expr}.{name}");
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
        // `JSON.stringify` drops the `togi.none:n` marker (ADR-0015),
        // so a possibly-empty payload uses an explicit tagged shape:
        // `None -> null`, `Some(v) -> { some: <encoded v> }`. A marker
        // `n >= 1` shifts down one level to the inner `Option` value.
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

/// The JS expression decoding `expr` to `ty` as a `Result` object
/// (`{ ok: true, value }` / `{ ok: false, error }`, ADR-0009):
/// runtime type/tag/field checks for primitives, `Option`, arrays,
/// tuples, records and results inline; `Type$decode(...)` calls for
/// derived nominals; pass-through for everything else.
#[allow(clippy::too_many_lines, reason = "one arm per decoded type shape")]
fn decode_expr(
  db: &dyn Db,
  package: Package,
  ty: &togi_types::Type,
  expr: &str,
  label: &str,
  current: &str,
  imports: &mut BTreeMap<String, BTreeSet<String>>,
) -> String {
  let err = |what: &str| {
    format!(
      "{{ ok: false, error: {} }}",
      js_sq(&format!("expected {label} to be {what}"))
    )
  };
  let check =
    |cond: String, what: &str| format!("({cond} ? {{ ok: true, value: {expr} }} : {})", err(what));
  match ty.data() {
    togi_types::TypeData::Int => check(
      format!("typeof {expr} === 'number' && Number.isInteger({expr})"),
      "Int",
    ),
    togi_types::TypeData::Number => check(format!("typeof {expr} === 'number'"), "Number"),
    togi_types::TypeData::Str => check(format!("typeof {expr} === 'string'"), "String"),
    togi_types::TypeData::Bool => check(format!("typeof {expr} === 'boolean'"), "Bool"),
    togi_types::TypeData::BigInt => check(format!("typeof {expr} === 'bigint'"), "BigInt"),
    togi_types::TypeData::Unit => check(format!("{expr} === undefined || {expr} === null"), "()"),
    togi_types::TypeData::Map(_key, value) => {
      let inner = decode_expr(db, package, value, "_v", label, current, imports);
      format!(
        "(typeof {expr} !== 'object' || {expr} === null || Array.isArray({expr}) ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: new Map(Object.entries({expr}).map(([_k, _v], _i) => [_k, _ds[_i].value])) }} : _ds.find((_d) => !_d.ok))(Object.entries({expr}).map(([_k, _v]) => {inner})))",
        err("Map")
      )
    },
    togi_types::TypeData::Set(elem) => {
      let inner = decode_expr(db, package, elem, "_v", label, current, imports);
      format!(
        "(!Array.isArray({expr}) ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: new Set(_ds.map((_d) => _d.value)) }} : _ds.find((_d) => !_d.ok))({expr}.map((_v) => {inner})))",
        err("Set")
      )
    },
    togi_types::TypeData::Array(elem) => {
      let inner = decode_expr(db, package, elem, "_v", label, current, imports);
      format!(
        "(!Array.isArray({expr}) ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: _ds.map((_d) => _d.value) }} : _ds.find((_d) => !_d.ok))({expr}.map((_v) => {inner})))",
        err("Array")
      )
    },
    togi_types::TypeData::Tuple(elems) => {
      let parts: Vec<String> = elems
        .iter()
        .enumerate()
        .map(|(index, elem)| {
          decode_expr(
            db,
            package,
            elem,
            &format!("{expr}[{index}]"),
            label,
            current,
            imports,
          )
        })
        .collect();
      format!(
        "(!Array.isArray({expr}) || {expr}.length !== {} ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: _ds.map((_d) => _d.value) }} : _ds.find((_d) => !_d.ok))([{}]))",
        elems.len(),
        err("tuple"),
        parts.join(", ")
      )
    },
    togi_types::TypeData::Record { fields, .. } => {
      if fields.is_empty() {
        return check(
          format!("typeof {expr} === 'object' && {expr} !== null"),
          "object",
        );
      }
      let parts: Vec<String> = fields
        .iter()
        .map(|(name, field_ty)| {
          decode_expr(
            db,
            package,
            field_ty,
            &format!("{expr}.{name}"),
            &format!("{label}.{name}"),
            current,
            imports,
          )
        })
        .collect();
      let values: Vec<String> = fields
        .iter()
        .enumerate()
        .map(|(index, (name, _))| format!("{}: _ds[{index}].value", js_key(name)))
        .collect();
      format!(
        "(typeof {expr} !== 'object' || {expr} === null ? {} : ((_ds) => _ds.every((_d) => _d.ok) ? {{ ok: true, value: {{ {} }} }} : _ds.find((_d) => !_d.ok))([{}]))",
        err("object"),
        values.join(", "),
        parts.join(", ")
      )
    },
    togi_types::TypeData::Nominal { decl, args, .. }
      if decl.module == "core" && decl.name == "Option" =>
    {
      let inner_ty = args
        .first()
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      if inner_ty.may_be_empty() {
        // The tagged JSON shape `Encode` emits (ADR-0015): `null` is
        // `None`; `{ some: v }` is `Some` of the decoded payload,
        // re-encoded into the runtime marker representation
        // (`undefined` payload -> `Symbol.for('togi.none:1')`, a
        // marker `n` -> `n + 1`).
        let inner = decode_expr(
          db,
          package,
          &inner_ty,
          &format!("{expr}.some"),
          label,
          current,
          imports,
        );
        format!(
          "({expr} === undefined || {expr} === null ? {{ ok: true, value: undefined }} : (typeof {expr} !== 'object' || {expr} === null || !('some' in {expr}) ? {} : ((_d) => _d.ok ? {{ ok: true, value: (_d.value === undefined ? Symbol.for('togi.none:1') : (typeof _d.value === 'symbol' && Symbol.keyFor(_d.value) !== undefined && Symbol.keyFor(_d.value).startsWith('togi.none:') ? Symbol.for('togi.none:' + (parseInt(Symbol.keyFor(_d.value).slice(10), 10) + 1)) : _d.value)) }} : _d)({inner})))",
          err("Option")
        )
      } else {
        let inner = decode_expr(db, package, &inner_ty, expr, label, current, imports);
        format!(
          "({expr} === undefined || {expr} === null ? {{ ok: true, value: undefined }} : {inner})"
        )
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
      let ok_code = decode_expr(
        db,
        package,
        &ok_ty,
        &format!("{expr}.value"),
        label,
        current,
        imports,
      );
      let err_code = decode_expr(
        db,
        package,
        &err_ty,
        &format!("{expr}.error"),
        label,
        current,
        imports,
      );
      format!(
        "(typeof {expr} !== 'object' || {expr} === null || typeof {expr}.ok !== 'boolean' ? {} : {expr}.ok ? ((_d) => _d.ok ? {{ ok: true, value: _d.value }} : _d)({ok_code}) : ((_d) => _d.ok ? {{ ok: false, error: _d.value }} : _d)({err_code}))",
        err("Result")
      )
    },
    togi_types::TypeData::Nominal { decl, .. } if decl.module != "core" => {
      if decl_derives_kind(db, package, decl, "decode") {
        let js_name = derived_js_name(decl, "decode", current, imports);
        format!("{js_name}({expr})")
      } else {
        format!("{{ ok: true, value: {expr} }}")
      }
    },
    _ => format!("{{ ok: true, value: {expr} }}"),
  }
}

/// The JS expression rendering a value of type `ty` held in `expr`
/// for `Type$inspect` (ADR-0009).
#[allow(
  clippy::format_push_string,
  reason = "assembling one generated inspect expression"
)]
fn inspect_expr(
  db: &dyn Db,
  package: Package,
  ty: &togi_types::Type,
  expr: &str,
  current: &str,
  imports: &mut BTreeMap<String, BTreeSet<String>>,
) -> String {
  let fallback = format!(
    "(typeof {expr} === 'object' && {expr} !== null ? JSON.stringify({expr}) : String({expr}))"
  );
  match ty.data() {
    togi_types::TypeData::Str => expr.to_owned(),
    togi_types::TypeData::Int
    | togi_types::TypeData::Number
    | togi_types::TypeData::Bool
    | togi_types::TypeData::BigInt => format!("String({expr})"),
    togi_types::TypeData::Unit => "'()'".to_owned(),
    togi_types::TypeData::Array(elem) => {
      let inner = inspect_expr(db, package, elem, "_v", current, imports);
      format!("('[' + {expr}.map((_v) => {inner}).join(', ') + ']')")
    },
    togi_types::TypeData::Tuple(elems) => {
      let mut out = "('['".to_owned();
      for (index, elem) in elems.iter().enumerate() {
        if index > 0 {
          out.push_str(" + ', '");
        }
        out.push_str(&format!(
          " + {}",
          inspect_expr(
            db,
            package,
            elem,
            &format!("{expr}[{index}]"),
            current,
            imports
          )
        ));
      }
      out.push_str(" + ']')");
      out
    },
    togi_types::TypeData::Record { fields, .. } => {
      if fields.is_empty() {
        return fallback;
      }
      let mut out = "('{ '".to_owned();
      for (index, (name, field_ty)) in fields.iter().enumerate() {
        if index > 0 {
          out.push_str(" + ', '");
        }
        out.push_str(&format!(
          " + {} + ': ' + {}",
          js_sq(name),
          inspect_expr(
            db,
            package,
            field_ty,
            &format!("{expr}.{name}"),
            current,
            imports
          )
        ));
      }
      out.push_str(" + ' }')");
      out
    },
    togi_types::TypeData::Nominal { decl, args, .. }
      if decl.module == "core" && decl.name == "Option" =>
    {
      let inner_ty = args
        .first()
        .cloned()
        .unwrap_or_else(togi_types::Type::unknown);
      format!(
        "({expr} === undefined ? 'None' : {})",
        inspect_expr(db, package, &inner_ty, expr, current, imports)
      )
    },
    togi_types::TypeData::Nominal { decl, .. } if decl.module != "core" => {
      if decl_derives_kind(db, package, decl, "inspect") {
        let js_name = derived_js_name(decl, "inspect", current, imports);
        format!("{js_name}({expr})")
      } else {
        fallback
      }
    },
    _ => fallback,
  }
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
fn derived_functions(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
) -> (String, BTreeMap<String, BTreeSet<String>>) {
  let current = file.path(db).to_owned();
  let mut imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
  let mut out = String::new();
  // Types exported through a local `export { User }` list (rather
  // than `export struct User`) export their derived functions too,
  // matching the `.d.ts` declarations.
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
        // A single-field newtype is the raw inner value at runtime,
        // not an object, so the object check applies only to the
        // fielded/empty shapes below.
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

/// The relative `.tg` specifier naming `module` from a module at
/// `from_path` (both package-relative): `../` per directory to climb
/// past the common prefix, `./` when none.
fn relative_method_specifier(from_path: &str, module: &str) -> String {
  let mut from_parts: Vec<&str> = from_path.split('/').collect();
  from_parts.pop();
  let module_parts: Vec<&str> = module.split('/').collect();
  let mut common = 0_usize;
  while common < from_parts.len()
    && common < module_parts.len()
    && from_parts[common] == module_parts[common]
  {
    common += 1;
  }
  let mut spec = String::new();
  for _ in common .. from_parts.len() {
    spec.push_str("../");
  }
  spec.push_str(&module_parts[common ..].join("/"));
  if spec.starts_with('.') {
    spec
  } else {
    format!("./{spec}")
  }
}

/// The local name for a JSX runtime helper: the conventional `_jsx` /
/// `_jsxs` / `_Fragment` spelling, suffixed (`_jsx$1`, …) when a user
/// name in this module already claims it.
fn jsx_helper_name(preferred: &str, all_user_names: &BTreeSet<String>) -> String {
  if !all_user_names.contains(preferred) {
    return preferred.to_owned();
  }
  let mut suffix = 1_u32;
  loop {
    let candidate = format!("{preferred}${suffix}");
    if !all_user_names.contains(&candidate) {
      return candidate;
    }
    suffix += 1;
  }
}

/// Prints the lowered statements as a module: oxc codegen with a source
/// map naming the package-relative `.tg` path, plus the
/// `sourceMappingURL` comment for the `<stem>.js.map` written beside the
/// JavaScript (so Node's `--enable-source-maps` finds it anywhere).
fn print_program<'a>(
  builder: &AstBuilder<'a>,
  statements: Vec<Statement<'a>>,
  source_text: &'a str,
  source_len: usize,
  source_path: &str,
) -> EmitOutput {
  let mut body = ArenaVec::new_in(builder);
  for statement in statements {
    body.push(statement);
  }
  let program = oxc_ast::ast::Program::new(
    Span::new(0, u32::try_from(source_len).unwrap_or(u32::MAX)),
    SourceType::mjs(),
    source_text,
    ArenaVec::new_in(builder),
    None,
    ArenaVec::new_in(builder),
    body,
    builder,
  );
  let options = CodegenOptions {
    single_quote: true,
    indent_char: IndentChar::Space,
    indent_width: 2,
    source_map_path: Some(PathBuf::from(source_path)),
    ..CodegenOptions::default()
  };
  let output = Codegen::new().with_options(options).build(&program);
  let stem = PathBuf::from(source_path)
    .file_stem()
    .and_then(|stem| stem.to_str())
    .unwrap_or("main")
    .to_owned();
  let mut code = output.code;
  if !code.ends_with('\n') {
    code.push('\n');
  }
  code.push_str("//# sourceMappingURL=");
  code.push_str(&stem);
  code.push_str(".js.map\n");
  EmitOutput {
    code: Some(code),
    source_map: output.map.map(|map| map.to_json_string()),
  }
}

/// One codegen scope: source name → JavaScript name, plus every JavaScript
/// name declared in this scope (renaming must not collide within a scope).
/// `js_block` marks the scope that owns a JavaScript block (a function
/// body, a branch or loop body wrapped in braces, the module): renaming
/// stops at it. Logical togi blocks flattened into an enclosing sink
/// push a non-`js_block` scope instead — their declarations land in the
/// enclosing JavaScript block, so a later binding there must not reuse
/// their names (see `bind_here`).
#[derive(Debug, Clone, Default)]
struct Scope {
  map: BTreeMap<String, String>,
  js_names: BTreeSet<String>,
  js_block: bool,
}

impl Scope {
  /// Binds `name` in this scope and returns its JavaScript name: the name
  /// itself, unless this scope already declared it (same-scope shadowing),
  /// in which case the first free `name$N` that no user binding uses.
  fn bind(&mut self, name: &str, all_user_names: &BTreeSet<String>) -> String {
    let js = if self.js_names.contains(name) {
      let mut suffix = 1_u32;
      loop {
        let candidate = format!("{name}${suffix}");
        if !self.js_names.contains(&candidate) && !all_user_names.contains(&candidate) {
          break candidate;
        }
        suffix += 1;
      }
    } else {
      name.to_owned()
    };
    self.js_names.insert(js.clone());
    self.map.insert(name.to_owned(), js.clone());
    js
  }
}

/// The module scope seeded with `fn` names (function declarations occupy
/// their names JavaScript-side; a later top-level `let` of the same name
/// renames instead of colliding).
fn seed_module_scope(tree: &togi_hir::ModuleItemTree, all_user_names: &BTreeSet<String>) -> Scope {
  let mut scope = Scope {
    js_block: true,
    ..Scope::default()
  };
  for item in &tree.items {
    match item {
      Item::Function(item) => {
        scope.bind(&item.js_name(), all_user_names);
      },
      Item::Import(item) =>
        for binding in &item.bindings {
          scope.bind(&binding.local, all_user_names);
        },
      _ => {},
    }
  }
  scope
}

/// Names used as values in this module: every plain `Expr::Name` in
/// every body, plus the local names a local `export { … }` re-exports
/// (those name a binding without an expression mentioning it). The
/// object of a member resolution classified as a constructor
/// (`shapes.Item`) is not a value use: the namespace import is erased
/// when it is used only for construction.
fn collect_used_names(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
) -> BTreeSet<String> {
  let mut names = BTreeSet::new();
  for item in &tree.items {
    if let Item::ExportNamed(item) = item
      && item.source.is_none()
    {
      for specifier in &item.specifiers {
        names.insert(specifier.name.clone());
      }
    }
    let with = togi_hir::function_body_with_source_map(db, file, item.id());
    let resolved = togi_hir::resolve_body(db, package, file, item.id());
    let ctor_exprs: BTreeSet<u32> = resolved
      .exprs
      .iter()
      .filter(|(_, resolved)| matches!(resolved, ResolvedExpr::Constructor(_)))
      .map(|(id, _)| id.0)
      .collect();
    let mut skip: BTreeSet<u32> = BTreeSet::new();
    for (index, expr) in with.body.exprs.iter().enumerate() {
      let id = u32::try_from(index).unwrap_or(u32::MAX);
      if ctor_exprs.contains(&id)
        && let Expr::Member { object, .. } = expr
      {
        skip.insert(object.0);
      }
    }
    for (index, expr) in with.body.exprs.iter().enumerate() {
      let id = u32::try_from(index).unwrap_or(u32::MAX);
      if skip.contains(&id) {
        continue;
      }
      if let Expr::Name(name) = expr {
        names.insert(name.clone());
      }
    }
  }
  names
}

/// Every name the user wrote anywhere in the module (bindings, references,
/// parameters, pattern leaves, `fn` names). Temporaries and rename
/// suffixes must avoid all of these.
fn collect_user_names(
  db: &dyn Db,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
) -> BTreeSet<String> {
  let mut names = BTreeSet::new();
  for item in &tree.items {
    match item {
      Item::Function(item) => {
        names.insert(item.name.clone());
        names.insert(item.js_name());
      },
      Item::Import(item) =>
        for binding in &item.bindings {
          names.insert(binding.local.clone());
        },
      Item::ExportNamed(item) =>
        for specifier in &item.specifiers {
          names.insert(specifier.name.clone());
          names.insert(specifier.exported().to_owned());
        },
      Item::ExportAll(item) =>
        if let Some(name) = &item.name {
          names.insert(name.clone());
        },
      _ => {},
    }
    let with = togi_hir::function_body_with_source_map(db, file, item.id());
    for param in &with.body.params {
      names.insert(param.name.clone());
    }
    for expr in &with.body.exprs {
      match expr {
        Expr::Name(name) => {
          names.insert(name.clone());
        },
        Expr::Closure { params, .. } =>
          for param in params {
            names.insert(param.name.clone());
          },
        _ => {},
      }
    }
    for pattern in &with.body.patterns {
      match pattern {
        Pattern::Bind { name, .. } | Pattern::Identifier { name, .. } => {
          names.insert(name.clone());
        },
        Pattern::PathVariant { segments, .. } => {
          names.extend(segments.iter().cloned());
        },
        _ => {},
      }
    }
  }
  names
}

/// The module scope a `fn` body resolves against: `fn` names, then every
/// top-level `let` binding in order (later ones shadow earlier ones),
/// renamed against the module scope as a whole. This mirrors resolution,
/// where a function body sees all top-level `let`s.
fn final_module_scope(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
  all_user_names: &BTreeSet<String>,
) -> Scope {
  let mut scope = seed_module_scope(tree, all_user_names);
  for item in &tree.items {
    if !matches!(item, Item::TopLevel(_)) {
      continue;
    }
    let body = togi_hir::function_body(db, file, item.id());
    let resolved = togi_hir::resolve_body(db, package, file, item.id());
    let classified: BTreeMap<PatternId, ResolvedPattern> = resolved.patterns.into_iter().collect();
    for statement in &body.statements {
      if let HirStatement::Let { pattern, .. } = statement {
        let mut binds = Vec::new();
        pattern_binds(&body, *pattern, &classified, &mut binds, 0);
        for (name, _) in binds {
          scope.bind(&name, all_user_names);
        }
      }
    }
  }
  scope
}

/// Every binding a pattern introduces, in source order, given the
/// classifications resolution recorded for the body (a classified bare
/// variant binds nothing; a type test binds its first field only).
fn pattern_binds(
  body: &Body,
  pattern: PatternId,
  classified: &BTreeMap<PatternId, ResolvedPattern>,
  out: &mut Vec<(String, bool)>,
  depth: usize,
) {
  if depth > 512 {
    return;
  }
  match body.patterns.get(pattern.index()) {
    Some(Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable })
      if name != "_" && !name.is_empty() && !classified.contains_key(&pattern) =>
    {
      out.push((name.clone(), *mutable));
    },
    Some(Pattern::Tuple(elements)) =>
      for element in elements.clone() {
        pattern_binds(body, element, classified, out, depth + 1);
      },
    Some(Pattern::Array(elements)) =>
      for element in elements.clone() {
        match element {
          ArrayPatternElement::Pattern(pattern) | ArrayPatternElement::Rest(Some(pattern)) =>
            pattern_binds(body, pattern, classified, out, depth + 1),
          ArrayPatternElement::Rest(None) => {},
        }
      },
    Some(Pattern::Or(alternatives)) =>
      if let Some(first) = alternatives.first().copied() {
        pattern_binds(body, first, classified, out, depth + 1);
      },
    Some(Pattern::Record { fields, .. }) =>
      for field in fields.clone() {
        pattern_binds(body, field.pattern, classified, out, depth + 1);
      },
    Some(Pattern::PathVariant { fields, .. }) => {
      let fields = fields.clone();
      match classified.get(&pattern) {
        Some(ResolvedPattern::TypeTest) =>
          if let Some(first) = fields.first() {
            pattern_binds(body, first.pattern, classified, out, depth + 1);
          },
        Some(ResolvedPattern::NumberConstant(_)) => {},
        _ =>
          for field in fields {
            pattern_binds(body, field.pattern, classified, out, depth + 1);
          },
      }
    },
    _ => {},
  }
}

/// The layout of an array pattern: how many elements precede its rest
/// element, how many follow it, and where the rest element sits.
fn array_layout(elements: &[ArrayPatternElement]) -> (usize, usize, Option<usize>) {
  let rest_at = elements
    .iter()
    .position(|element| matches!(element, ArrayPatternElement::Rest(_)));
  let pre = rest_at.unwrap_or(elements.len());
  let post = elements.len() - pre - usize::from(rest_at.is_some());
  (pre, post, rest_at)
}

fn assigns_in_expr(body: &Body, id: ExprId, name: &str, depth: usize) -> bool {
  if depth > 512 {
    return false;
  }
  let Some(expr) = body.exprs.get(id.index()) else {
    return false;
  };
  match expr {
    Expr::Block { statements, tail } =>
      statements
        .iter()
        .any(|stmt| assigns_in_stmt(body, stmt, name, depth + 1))
        || tail.is_some_and(|tail| assigns_in_expr(body, tail, name, depth + 1)),
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) => assigns_in_expr(body, *condition, name, depth + 1),
        IfCondition::Let { value, .. } => assigns_in_expr(body, *value, name, depth + 1),
      };
      in_condition
        || assigns_in_expr(body, *then_branch, name, depth + 1)
        || else_branch.is_some_and(|else_id| assigns_in_expr(body, else_id, name, depth + 1))
    },
    Expr::Match { subject, arms } =>
      assigns_in_expr(body, *subject, name, depth + 1)
        || arms.iter().any(|arm| {
          arm
            .guard
            .is_some_and(|guard| assigns_in_expr(body, guard, name, depth + 1))
            || assigns_in_expr(body, arm.body, name, depth + 1)
        }),
    Expr::Closure { body: inner, .. } | Expr::Unsafe(inner) =>
      assigns_in_expr(body, *inner, name, depth + 1),
    Expr::Handle { expr, clauses } =>
      assigns_in_expr(body, *expr, name, depth + 1)
        || clauses.iter().any(|clause| {
          let body_id = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => *body,
          };
          assigns_in_expr(body, body_id, name, depth + 1)
        }),
    Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
      assigns_in_expr(body, *left, name, depth + 1)
        || assigns_in_expr(body, *right, name, depth + 1),
    Expr::Unary { arg, .. }
    | Expr::Try(arg)
    | Expr::Propagate(arg)
    | Expr::Await(arg)
    | Expr::Spread(arg) => assigns_in_expr(body, *arg, name, depth + 1),
    Expr::Return(value) => value.is_some_and(|value| assigns_in_expr(body, value, name, depth + 1)),
    Expr::Array(elements) | Expr::Tuple(elements) => elements
      .iter()
      .any(|e| assigns_in_expr(body, *e, name, depth + 1)),
    Expr::Record { fields } => fields
      .iter()
      .any(|f| assigns_in_expr(body, f.value(), name, depth + 1)),
    Expr::Jsx {
      tag,
      attributes,
      children,
    } =>
      matches!(tag, JsxTag::Component(component) if assigns_in_expr(body, *component, name, depth + 1))
        || attributes
          .iter()
          .any(|a| assigns_in_expr(body, a.value(), name, depth + 1))
        || children
          .iter()
          .any(|e| assigns_in_expr(body, *e, name, depth + 1)),
    Expr::Template { exprs, .. } => exprs
      .iter()
      .any(|e| assigns_in_expr(body, *e, name, depth + 1)),
    Expr::Range { start, end, .. } =>
      assigns_in_expr(body, *start, name, depth + 1) || assigns_in_expr(body, *end, name, depth + 1),
    Expr::New { callee, args } =>
      assigns_in_expr(body, *callee, name, depth + 1)
        || args
          .iter()
          .any(|a| assigns_in_expr(body, *a, name, depth + 1)),
    Expr::Call { callee, args, .. } =>
      assigns_in_expr(body, *callee, name, depth + 1)
        || args.iter().any(|arg| match arg {
          CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
            assigns_in_expr(body, *value, name, depth + 1),
        }),
    Expr::Index { object, index } =>
      assigns_in_expr(body, *object, name, depth + 1)
        || assigns_in_expr(body, *index, name, depth + 1),
    Expr::Member { object, .. } => assigns_in_expr(body, *object, name, depth + 1),
    Expr::Name(_)
    | Expr::Path(_)
    | Expr::StringLiteral(_)
    | Expr::NumberLiteral(_)
    | Expr::BooleanLiteral(_)
    | Expr::Break
    | Expr::Continue
    | Expr::Unsupported { .. } => false,
  }
}
fn assigns_in_stmt(body: &Body, stmt: &HirStatement, name: &str, depth: usize) -> bool {
  if depth > 512 {
    return false;
  }
  match stmt {
    HirStatement::Assign { target, value, .. } => {
      let is_name = matches!(
        body.exprs.get(target.index()),
        Some(Expr::Name(target_name)) if target_name == name
      );
      is_name || assigns_in_expr(body, *value, name, depth + 1)
    },
    HirStatement::Let {
      init, else_block, ..
    } =>
      assigns_in_expr(body, *init, name, depth + 1)
        || else_block.is_some_and(|else_id| assigns_in_expr(body, else_id, name, depth + 1)),
    HirStatement::Expr(expr) => assigns_in_expr(body, *expr, name, depth + 1),
    HirStatement::Return(value) =>
      value.is_some_and(|value| assigns_in_expr(body, value, name, depth + 1)),
    HirStatement::For {
      pattern: _,
      iterable,
      body: loop_body,
    } => {
      let in_iterable = match iterable {
        ForIterable::Expr(iterable) => assigns_in_expr(body, *iterable, name, depth + 1),
        ForIterable::Range { start, end, .. } =>
          assigns_in_expr(body, *start, name, depth + 1)
            || assigns_in_expr(body, *end, name, depth + 1),
      };
      in_iterable || assigns_in_expr(body, *loop_body, name, depth + 1)
    },
    HirStatement::While {
      condition,
      body: loop_body,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) => assigns_in_expr(body, *condition, name, depth + 1),
        IfCondition::Let { value, .. } => assigns_in_expr(body, *value, name, depth + 1),
      };
      in_condition || assigns_in_expr(body, *loop_body, name, depth + 1)
    },
    HirStatement::LocalFn { .. }
    | HirStatement::Break
    | HirStatement::Continue
    | HirStatement::Unsupported { .. } => false,
  }
}

/// Whether `id` contains an `.await` of its own — nested closures do
/// not count, since an await inside a closure makes only that closure
/// `async`. Decides the `async` marker on `fn`s and closures (ADR-0007:
/// a function whose own body awaits is emitted `async`).
fn expr_contains_await(body: &Body, id: ExprId, depth: usize) -> bool {
  if depth > 512 {
    return false;
  }
  let Some(expr) = body.exprs.get(id.index()) else {
    return false;
  };
  match expr {
    Expr::Await(_) => true,
    Expr::Block { statements, tail } =>
      statements
        .iter()
        .any(|stmt| stmt_contains_await(body, stmt, depth + 1))
        || tail.is_some_and(|tail| expr_contains_await(body, tail, depth + 1)),
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) => expr_contains_await(body, *condition, depth + 1),
        IfCondition::Let { value, .. } => expr_contains_await(body, *value, depth + 1),
      };
      in_condition
        || expr_contains_await(body, *then_branch, depth + 1)
        || else_branch.is_some_and(|else_id| expr_contains_await(body, else_id, depth + 1))
    },
    Expr::Match { subject, arms } =>
      expr_contains_await(body, *subject, depth + 1)
        || arms.iter().any(|arm| {
          arm
            .guard
            .is_some_and(|guard| expr_contains_await(body, guard, depth + 1))
            || expr_contains_await(body, arm.body, depth + 1)
        }),
    Expr::Unsafe(inner) => expr_contains_await(body, *inner, depth + 1),
    Expr::Handle { expr, clauses } =>
      expr_contains_await(body, *expr, depth + 1)
        || clauses.iter().any(|clause| {
          let clause_body = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => *body,
          };
          expr_contains_await(body, clause_body, depth + 1)
        }),
    Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
      expr_contains_await(body, *left, depth + 1) || expr_contains_await(body, *right, depth + 1),
    Expr::Unary { arg, .. } | Expr::Try(arg) | Expr::Propagate(arg) | Expr::Spread(arg) =>
      expr_contains_await(body, *arg, depth + 1),
    Expr::Return(value) => value.is_some_and(|value| expr_contains_await(body, value, depth + 1)),
    Expr::Array(elements) | Expr::Tuple(elements) => elements
      .iter()
      .any(|e| expr_contains_await(body, *e, depth + 1)),
    Expr::Record { fields } => fields
      .iter()
      .any(|f| expr_contains_await(body, f.value(), depth + 1)),
    Expr::Jsx {
      tag,
      attributes,
      children,
    } =>
      matches!(tag, JsxTag::Component(component) if expr_contains_await(body, *component, depth + 1))
        || attributes
          .iter()
          .any(|a| expr_contains_await(body, a.value(), depth + 1))
        || children
          .iter()
          .any(|e| expr_contains_await(body, *e, depth + 1)),
    Expr::Template { exprs, .. } => exprs
      .iter()
      .any(|e| expr_contains_await(body, *e, depth + 1)),
    Expr::Range { start, end, .. } =>
      expr_contains_await(body, *start, depth + 1) || expr_contains_await(body, *end, depth + 1),
    Expr::New { callee, args } =>
      expr_contains_await(body, *callee, depth + 1)
        || args
          .iter()
          .any(|a| expr_contains_await(body, *a, depth + 1)),
    Expr::Call { callee, args, .. } =>
      expr_contains_await(body, *callee, depth + 1)
        || args.iter().any(|arg| match arg {
          CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
            expr_contains_await(body, *value, depth + 1),
        }),
    Expr::Index { object, index } =>
      expr_contains_await(body, *object, depth + 1) || expr_contains_await(body, *index, depth + 1),
    Expr::Member { object, .. } => expr_contains_await(body, *object, depth + 1),
    // A closure's own awaits do not count here: they make only the
    // closure `async`, decided when the closure itself is lowered.
    Expr::Closure { .. }
    | Expr::Name(_)
    | Expr::Path(_)
    | Expr::StringLiteral(_)
    | Expr::NumberLiteral(_)
    | Expr::BooleanLiteral(_)
    | Expr::Break
    | Expr::Continue
    | Expr::Unsupported { .. } => false,
  }
}

fn stmt_contains_await(body: &Body, stmt: &HirStatement, depth: usize) -> bool {
  if depth > 512 {
    return false;
  }
  match stmt {
    HirStatement::Let {
      init, else_block, ..
    } =>
      expr_contains_await(body, *init, depth + 1)
        || else_block.is_some_and(|else_id| expr_contains_await(body, else_id, depth + 1)),
    HirStatement::Assign { target, value, .. } =>
      expr_contains_await(body, *target, depth + 1) || expr_contains_await(body, *value, depth + 1),
    HirStatement::Expr(expr) => expr_contains_await(body, *expr, depth + 1),
    HirStatement::Return(value) =>
      value.is_some_and(|value| expr_contains_await(body, value, depth + 1)),
    HirStatement::For {
      iterable,
      body: loop_body,
      ..
    } => {
      let in_iterable = match iterable {
        ForIterable::Expr(iterable) => expr_contains_await(body, *iterable, depth + 1),
        ForIterable::Range { start, end, .. } =>
          expr_contains_await(body, *start, depth + 1) || expr_contains_await(body, *end, depth + 1),
      };
      in_iterable || expr_contains_await(body, *loop_body, depth + 1)
    },
    HirStatement::While {
      condition,
      body: loop_body,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) => expr_contains_await(body, *condition, depth + 1),
        IfCondition::Let { value, .. } => expr_contains_await(body, *value, depth + 1),
      };
      in_condition || expr_contains_await(body, *loop_body, depth + 1)
    },
    HirStatement::LocalFn { .. }
    | HirStatement::Break
    | HirStatement::Continue
    | HirStatement::Unsupported { .. } => false,
  }
}

/// Whether a `fn` body's own statements or tail contain an `.await`.
fn body_contains_await(body: &Body) -> bool {
  body
    .statements
    .iter()
    .any(|stmt| stmt_contains_await(body, stmt, 0))
    || body
      .tail
      .is_some_and(|tail| expr_contains_await(body, tail, 0))
}

/// Whether any of `names` is referenced inside a nested closure,
/// local `fn` or handler clause of `statements`/`tail` — capturing
/// such a name would observe the loop-carried parameter of a later
/// `_tco` iteration instead of the call's own binding, so a function
/// that captures a parameter never qualifies for tail-call emission.
/// Conservative: a nested binding shadowing the name still counts.
fn params_captured(
  body: &Body,
  statements: &[HirStatement],
  tail: Option<ExprId>,
  names: &BTreeSet<String>,
) -> bool {
  statements
    .iter()
    .any(|stmt| stmt_captures_param(body, stmt, names, false, 0))
    || tail.is_some_and(|tail| expr_captures_param(body, tail, names, false, 0))
}

#[allow(
  clippy::too_many_lines,
  reason = "one arm per expression kind, each recursing into sub-expressions"
)]
fn expr_captures_param(
  body: &Body,
  id: ExprId,
  names: &BTreeSet<String>,
  in_closure: bool,
  depth: usize,
) -> bool {
  if depth > 512 {
    return false;
  }
  let Some(expr) = body.exprs.get(id.index()) else {
    return false;
  };
  match expr {
    Expr::Name(name) => in_closure && names.contains(name),
    Expr::Block { statements, tail } =>
      statements
        .iter()
        .any(|stmt| stmt_captures_param(body, stmt, names, in_closure, depth + 1))
        || tail.is_some_and(|tail| expr_captures_param(body, tail, names, in_closure, depth + 1)),
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) =>
          expr_captures_param(body, *condition, names, in_closure, depth + 1),
        IfCondition::Let { value, .. } =>
          expr_captures_param(body, *value, names, in_closure, depth + 1),
      };
      in_condition
        || expr_captures_param(body, *then_branch, names, in_closure, depth + 1)
        || else_branch
          .is_some_and(|else_id| expr_captures_param(body, else_id, names, in_closure, depth + 1))
    },
    Expr::Match { subject, arms } =>
      expr_captures_param(body, *subject, names, in_closure, depth + 1)
        || arms.iter().any(|arm| {
          arm
            .guard
            .is_some_and(|guard| expr_captures_param(body, guard, names, in_closure, depth + 1))
            || expr_captures_param(body, arm.body, names, in_closure, depth + 1)
        }),
    // A closure body captures everything it references; handler
    // clauses are arrows too, while the handled expression runs in
    // the enclosing scope.
    Expr::Closure { body: inner, .. } => expr_captures_param(body, *inner, names, true, depth + 1),
    Expr::Unsafe(inner) => expr_captures_param(body, *inner, names, in_closure, depth + 1),
    Expr::Handle { expr, clauses } =>
      expr_captures_param(body, *expr, names, in_closure, depth + 1)
        || clauses.iter().any(|clause| {
          let clause_body = match clause {
            togi_hir::HandlerClause::Operation { body, .. }
            | togi_hir::HandlerClause::Return { body, .. } => *body,
          };
          expr_captures_param(body, clause_body, names, true, depth + 1)
        }),
    Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
      expr_captures_param(body, *left, names, in_closure, depth + 1)
        || expr_captures_param(body, *right, names, in_closure, depth + 1),
    Expr::Unary { arg, .. }
    | Expr::Try(arg)
    | Expr::Propagate(arg)
    | Expr::Await(arg)
    | Expr::Spread(arg) => expr_captures_param(body, *arg, names, in_closure, depth + 1),
    Expr::Return(value) =>
      value.is_some_and(|value| expr_captures_param(body, value, names, in_closure, depth + 1)),
    Expr::Array(elements) | Expr::Tuple(elements) => elements
      .iter()
      .any(|e| expr_captures_param(body, *e, names, in_closure, depth + 1)),
    Expr::Record { fields } => fields
      .iter()
      .any(|f| expr_captures_param(body, f.value(), names, in_closure, depth + 1)),
    Expr::Jsx {
      tag,
      attributes,
      children,
    } =>
      matches!(tag, JsxTag::Component(component) if expr_captures_param(body, *component, names, in_closure, depth + 1))
        || attributes
          .iter()
          .any(|a| expr_captures_param(body, a.value(), names, in_closure, depth + 1))
        || children
          .iter()
          .any(|e| expr_captures_param(body, *e, names, in_closure, depth + 1)),
    Expr::Template { exprs, .. } => exprs
      .iter()
      .any(|e| expr_captures_param(body, *e, names, in_closure, depth + 1)),
    Expr::Range { start, end, .. } =>
      expr_captures_param(body, *start, names, in_closure, depth + 1)
        || expr_captures_param(body, *end, names, in_closure, depth + 1),
    Expr::New { callee, args } =>
      expr_captures_param(body, *callee, names, in_closure, depth + 1)
        || args
          .iter()
          .any(|a| expr_captures_param(body, *a, names, in_closure, depth + 1)),
    Expr::Call { callee, args, .. } =>
      expr_captures_param(body, *callee, names, in_closure, depth + 1)
        || args.iter().any(|arg| match arg {
          CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
            expr_captures_param(body, *value, names, in_closure, depth + 1),
        }),
    Expr::Index { object, index } =>
      expr_captures_param(body, *object, names, in_closure, depth + 1)
        || expr_captures_param(body, *index, names, in_closure, depth + 1),
    Expr::Member { object, .. } => expr_captures_param(body, *object, names, in_closure, depth + 1),
    Expr::Path(_)
    | Expr::StringLiteral(_)
    | Expr::NumberLiteral(_)
    | Expr::BooleanLiteral(_)
    | Expr::Break
    | Expr::Continue
    | Expr::Unsupported { .. } => false,
  }
}

fn stmt_captures_param(
  body: &Body,
  stmt: &HirStatement,
  names: &BTreeSet<String>,
  in_closure: bool,
  depth: usize,
) -> bool {
  if depth > 512 {
    return false;
  }
  match stmt {
    HirStatement::Let {
      init, else_block, ..
    } =>
      expr_captures_param(body, *init, names, in_closure, depth + 1)
        || else_block
          .is_some_and(|else_id| expr_captures_param(body, else_id, names, in_closure, depth + 1)),
    HirStatement::Assign { target, value, .. } =>
      expr_captures_param(body, *target, names, in_closure, depth + 1)
        || expr_captures_param(body, *value, names, in_closure, depth + 1),
    HirStatement::Expr(expr) => expr_captures_param(body, *expr, names, in_closure, depth + 1),
    HirStatement::Return(value) =>
      value.is_some_and(|value| expr_captures_param(body, value, names, in_closure, depth + 1)),
    HirStatement::For {
      iterable,
      body: loop_body,
      ..
    } => {
      let in_iterable = match iterable {
        ForIterable::Expr(iterable) =>
          expr_captures_param(body, *iterable, names, in_closure, depth + 1),
        ForIterable::Range { start, end, .. } =>
          expr_captures_param(body, *start, names, in_closure, depth + 1)
            || expr_captures_param(body, *end, names, in_closure, depth + 1),
      };
      in_iterable || expr_captures_param(body, *loop_body, names, in_closure, depth + 1)
    },
    HirStatement::While {
      condition,
      body: loop_body,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) =>
          expr_captures_param(body, *condition, names, in_closure, depth + 1),
        IfCondition::Let { value, .. } =>
          expr_captures_param(body, *value, names, in_closure, depth + 1),
      };
      in_condition || expr_captures_param(body, *loop_body, names, in_closure, depth + 1)
    },
    // A local `fn` definition is a closure expression: its body
    // captures what it references.
    HirStatement::LocalFn { definition, .. } =>
      expr_captures_param(body, *definition, names, in_closure, depth + 1),
    HirStatement::Break | HirStatement::Continue | HirStatement::Unsupported { .. } => false,
  }
}

/// Whether `id` contains a construct tied to the enclosing function
/// or loop it was written in — `return`, `?` propagation, `.await`,
/// or a `break`/`continue` outside a loop in `id` itself. Nested
/// closures and handler clauses are their own boundary and are not
/// descended into: a closure body free of these can be emitted
/// inline where a call to the closure would have stood.
fn expr_escapes_enclosing_fn(body: &Body, id: ExprId, loop_depth: usize, depth: usize) -> bool {
  if depth > 512 {
    return false;
  }
  let Some(expr) = body.exprs.get(id.index()) else {
    return false;
  };
  match expr {
    Expr::Return(_) | Expr::Propagate(_) | Expr::Await(_) => true,
    Expr::Break | Expr::Continue => loop_depth == 0,
    Expr::Block { statements, tail } =>
      statements
        .iter()
        .any(|stmt| stmt_escapes_enclosing_fn(body, stmt, loop_depth, depth + 1))
        || tail.is_some_and(|tail| expr_escapes_enclosing_fn(body, tail, loop_depth, depth + 1)),
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) =>
          expr_escapes_enclosing_fn(body, *condition, loop_depth, depth + 1),
        IfCondition::Let { value, .. } =>
          expr_escapes_enclosing_fn(body, *value, loop_depth, depth + 1),
      };
      in_condition
        || expr_escapes_enclosing_fn(body, *then_branch, loop_depth, depth + 1)
        || else_branch
          .is_some_and(|branch| expr_escapes_enclosing_fn(body, branch, loop_depth, depth + 1))
    },
    Expr::Match { subject, arms } =>
      expr_escapes_enclosing_fn(body, *subject, loop_depth, depth + 1)
        || arms.iter().any(|arm| {
          arm
            .guard
            .is_some_and(|guard| expr_escapes_enclosing_fn(body, guard, loop_depth, depth + 1))
            || expr_escapes_enclosing_fn(body, arm.body, loop_depth, depth + 1)
        }),
    Expr::Unsafe(inner) => expr_escapes_enclosing_fn(body, *inner, loop_depth, depth + 1),
    // Handler clauses run as their own arrows: only the handled
    // expression shares the enclosing function.
    Expr::Handle { expr, .. } => expr_escapes_enclosing_fn(body, *expr, loop_depth, depth + 1),
    Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
      expr_escapes_enclosing_fn(body, *left, loop_depth, depth + 1)
        || expr_escapes_enclosing_fn(body, *right, loop_depth, depth + 1),
    Expr::Unary { arg, .. } | Expr::Try(arg) | Expr::Spread(arg) =>
      expr_escapes_enclosing_fn(body, *arg, loop_depth, depth + 1),
    Expr::Array(elements) | Expr::Tuple(elements) => elements
      .iter()
      .any(|element| expr_escapes_enclosing_fn(body, *element, loop_depth, depth + 1)),
    Expr::Record { fields } => fields
      .iter()
      .any(|field| expr_escapes_enclosing_fn(body, field.value(), loop_depth, depth + 1)),
    Expr::Jsx {
      tag,
      attributes,
      children,
    } =>
      matches!(tag, JsxTag::Component(component) if expr_escapes_enclosing_fn(body, *component, loop_depth, depth + 1))
        || attributes
          .iter()
          .any(|a| expr_escapes_enclosing_fn(body, a.value(), loop_depth, depth + 1))
        || children
          .iter()
          .any(|e| expr_escapes_enclosing_fn(body, *e, loop_depth, depth + 1)),
    Expr::Template { exprs, .. } => exprs
      .iter()
      .any(|expr| expr_escapes_enclosing_fn(body, *expr, loop_depth, depth + 1)),
    Expr::Range { start, end, .. } =>
      expr_escapes_enclosing_fn(body, *start, loop_depth, depth + 1)
        || expr_escapes_enclosing_fn(body, *end, loop_depth, depth + 1),
    Expr::New { callee, args } =>
      expr_escapes_enclosing_fn(body, *callee, loop_depth, depth + 1)
        || args
          .iter()
          .any(|arg| expr_escapes_enclosing_fn(body, *arg, loop_depth, depth + 1)),
    Expr::Call { callee, args, .. } =>
      expr_escapes_enclosing_fn(body, *callee, loop_depth, depth + 1)
        || args.iter().any(|arg| match arg {
          CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
            expr_escapes_enclosing_fn(body, *value, loop_depth, depth + 1),
        }),
    Expr::Index { object, index } =>
      expr_escapes_enclosing_fn(body, *object, loop_depth, depth + 1)
        || expr_escapes_enclosing_fn(body, *index, loop_depth, depth + 1),
    Expr::Member { object, .. } => expr_escapes_enclosing_fn(body, *object, loop_depth, depth + 1),
    Expr::Closure { .. }
    | Expr::Name(_)
    | Expr::Path(_)
    | Expr::StringLiteral(_)
    | Expr::NumberLiteral(_)
    | Expr::BooleanLiteral(_)
    | Expr::Unsupported { .. } => false,
  }
}

fn stmt_escapes_enclosing_fn(
  body: &Body,
  stmt: &HirStatement,
  loop_depth: usize,
  depth: usize,
) -> bool {
  if depth > 512 {
    return false;
  }
  match stmt {
    HirStatement::Return(_) => true,
    HirStatement::Break | HirStatement::Continue => loop_depth == 0,
    HirStatement::Let {
      init, else_block, ..
    } =>
      expr_escapes_enclosing_fn(body, *init, loop_depth, depth + 1)
        || else_block
          .is_some_and(|block| expr_escapes_enclosing_fn(body, block, loop_depth, depth + 1)),
    HirStatement::Assign { target, value, .. } =>
      expr_escapes_enclosing_fn(body, *target, loop_depth, depth + 1)
        || expr_escapes_enclosing_fn(body, *value, loop_depth, depth + 1),
    HirStatement::Expr(expr) => expr_escapes_enclosing_fn(body, *expr, loop_depth, depth + 1),
    HirStatement::For {
      iterable,
      body: loop_body,
      ..
    } => {
      let in_iterable = match iterable {
        ForIterable::Expr(iterable) =>
          expr_escapes_enclosing_fn(body, *iterable, loop_depth, depth + 1),
        ForIterable::Range { start, end, .. } =>
          expr_escapes_enclosing_fn(body, *start, loop_depth, depth + 1)
            || expr_escapes_enclosing_fn(body, *end, loop_depth, depth + 1),
      };
      in_iterable || expr_escapes_enclosing_fn(body, *loop_body, loop_depth + 1, depth + 1)
    },
    HirStatement::While {
      condition,
      body: loop_body,
    } => {
      let in_condition = match condition {
        IfCondition::Expr(condition) =>
          expr_escapes_enclosing_fn(body, *condition, loop_depth, depth + 1),
        IfCondition::Let { value, .. } =>
          expr_escapes_enclosing_fn(body, *value, loop_depth, depth + 1),
      };
      in_condition || expr_escapes_enclosing_fn(body, *loop_body, loop_depth + 1, depth + 1)
    },
    HirStatement::LocalFn { .. } | HirStatement::Unsupported { .. } => false,
  }
}

/// The parts of an `if` expression, bundled for the lowering helpers.
#[derive(Clone, Copy)]
struct IfParts {
  condition: IfCondition,
  then_branch: ExprId,
  else_branch: Option<ExprId>,
  span: Span,
}

/// Where a flattening expression's value goes: assigned to an
/// already-declared variable, returned from the enclosing function
/// (tail position), or discarded (statement position). Position-aware
/// emission lets a `match` in tail position `return` from each arm and
/// a statement `match` emit its arm bodies as plain statements, with
/// no result temporary in either case.
#[derive(Clone, PartialEq, Eq)]
enum ValueTarget {
  Assign(String),
  Return,
  Discard,
}

impl ValueTarget {
  fn assign(name: &str) -> Self {
    Self::Assign(name.to_owned())
  }
}

/// The parts of a `match`, bundled for the lowering helpers.
#[derive(Clone)]
struct MatchParts<'a> {
  /// The match expression itself (its exhaustiveness is keyed by it).
  id: ExprId,
  subject: ExprId,
  arms: &'a [MatchArm],
  target: ValueTarget,
  span: Span,
}

/// Runtime context shared by the match arm emitters.
#[derive(Clone)]
struct MatchCtx<'a> {
  subject_temp: &'a str,
  target: ValueTarget,
  span: Span,
  /// Whether type checking proved the match exhaustive over a
  /// concrete type: the final runtime throw is then dropped.
  /// `Extern`/`Unknown` subjects keep it (they require a catch-all
  /// arm, and inference never records them exhaustive).
  exhaustive: bool,
}

/// The parts of a `?` lowering, bundled for the helpers.
#[derive(Clone, Copy)]
struct PropagateParts<'a> {
  /// The propagate expression itself (its typed kind is keyed by it).
  id: ExprId,
  argument: ExprId,
  target: &'a str,
  span: Span,
}

/// The parts of an intrinsic method call, bundled for the helpers.
#[derive(Clone, Copy)]
struct IntrinsicParts<'a> {
  /// The call expression itself (its intrinsic record is keyed by it).
  id: ExprId,
  object: ExprId,
  name: &'a str,
  args: &'a [CallArg],
  span: Span,
}

/// The parts of a presence-checked built-in member call, bundled.
#[derive(Clone, Copy)]
struct SpecialParts<'a> {
  object: ExprId,
  name: &'a str,
  args: &'a [CallArg],
  span: Span,
}

/// The parts of a method call lowering, bundled for the helpers.
#[derive(Clone, Copy)]
struct MethodCallParts<'a> {
  /// The callee expression (its type decides the evidence argument).
  callee_id: ExprId,
  /// The resolved method call.
  call: &'a togi_types::MethodCall,
  /// The written arguments.
  args: &'a [CallArg],
  span: Span,
}

/// The parts of a `handle` lowering, bundled for the helpers.
#[derive(Clone, Copy)]
struct HandleParts<'a> {
  /// The `handle` expression itself (its clause effects key it).
  id: ExprId,
  /// The handled expression.
  expr: ExprId,
  /// The handler clauses, in order.
  clauses: &'a [togi_hir::HandlerClause],
  /// Where the handled value goes.
  target: &'a ValueTarget,
}

/// The parts of a constructor call lowering, bundled for the helpers.
#[derive(Clone, Copy)]
struct ConstructParts<'a> {
  target: &'a ConstructorTarget,
  args: &'a [CallArg],
  span: Span,
  call_id: Option<ExprId>,
}

/// A segment of a pattern-access path from a subject temporary.
#[derive(Clone, PartialEq, Eq)]
enum PathSeg {
  Key(String),
  Index(usize),
  /// An index counted back from the end of an array (`length - offset`).
  IndexFromEnd(usize),
  /// `subject.slice(start, -trailing)`: the middle of an array pattern's
  /// rest element.
  Slice {
    /// The first included index.
    start: usize,
    /// How many trailing elements the slice excludes.
    trailing: usize,
  },
  /// Unwrap one `Option` layer (ADR-0015): the value so far is the
  /// encoded `Option<T>`; the segment yields the encoded `T`,
  /// shifting a `togi.none:n` marker down one level (or to
  /// `undefined` at level 1) when `T` may be empty.
  DecodeOption(togi_types::Type),
}

/// Whether an effect row needs evidence passing (ADR-0007): it
/// contains a handled (non-native) effect or an effect variable.
/// Natives (`Async`/`Js`) have no evidence.
fn row_needs_evidence(row: &togi_types::EffectRow) -> bool {
  row.effects.iter().any(|app| !app.is_native()) || !row.vars.is_empty()
}

/// Whether any effect in `row` declares a `ctl` operation (ADR-0016):
/// a function with such a residual row emits as a generator.
fn row_has_ctl_effect(db: &dyn Db, package: Package, row: &togi_types::EffectRow) -> bool {
  row
    .effects
    .iter()
    .any(|app| togi_types::effect_has_ctl(db, package, &app.decl))
}

#[allow(
  clippy::struct_excessive_bools,
  reason = "independent emission-mode flags (JSX helpers, test mode)"
)]
struct Emitter<'a> {
  builder: AstBuilder<'a>,
  temp_counter: usize,
  scopes: Vec<Scope>,
  all_user_names: BTreeSet<String>,
  final_module_scope: Scope,
  /// The package being emitted, for resolving relative `.tg` specifiers.
  package: Package,
  /// This module's package-relative path (the base for specifiers).
  from_path: String,
  /// Names referenced as values anywhere in this module (plus the local
  /// names of local `export { … }` specifiers): an imported binding
  /// outside this set — or one whose target export is type-only — is
  /// erased from the emitted import.
  used_names: BTreeSet<String>,
  /// Resolution classifications for the body currently being emitted,
  /// keyed by arena index (`ExprId.0` / `PatternId.0`).
  expr_resolved: BTreeMap<u32, ResolvedExpr>,
  /// Pattern classifications for the current body, by arena index.
  pattern_resolved: BTreeMap<u32, ResolvedPattern>,
  /// Matches of the current body inference proved exhaustive, by
  /// arena index.
  exhaustive_matches: BTreeSet<u32>,
  /// How each `?` of the current body was typed (typed `Option`,
  /// typed `Result`, or `Dynamic` for an opaque operand).
  propagates: BTreeMap<u32, togi_types::PropagateKind>,
  /// Intrinsic `Option`/`Result` calls of the current body, by
  /// call-expression arena index.
  intrinsic_calls: BTreeMap<u32, togi_types::IntrinsicCall>,
  /// Payload types of `Some(…)` constructions of the current body.
  some_payloads: BTreeMap<u32, togi_types::Type>,
  /// Concrete types pinned by built-in `decode::<T>(…)` calls of the
  /// current body, by call-expression arena index.
  decode_calls: BTreeMap<u32, togi_types::Type>,
  /// Synthetic `decode` helper functions this module needs, in
  /// first-use order: `(js name, pinned type)`. Each helper's body is
  /// the codec generator's output for its type, appended like the
  /// derived functions (ADR-0009).
  decode_helpers: Vec<(String, togi_types::Type)>,
  /// Pruned expression types of the current body (the receiver
  /// types intrinsic and built-in member calls dispatch on).
  expr_types: BTreeMap<u32, togi_types::Type>,
  /// Pruned pattern subject types of the current body (the
  /// `Option<T>` a `Some` pattern decodes against).
  pattern_types: BTreeMap<u32, togi_types::Type>,
  /// Method calls inference resolved, by call-expression arena index.
  method_calls: BTreeMap<u32, togi_types::MethodCall>,
  /// Method values inference resolved, by expression arena index.
  method_values: BTreeMap<u32, togi_types::MethodValue>,
  /// Cross-module method functions this module references, by
  /// declaring module path: emitted as imports at the top.
  method_imports: BTreeMap<String, BTreeSet<String>>,
  /// Nested-`None` decode temporaries declared for the pattern
  /// subject currently being matched, keyed by subject and path
  /// (see [`Self::declare_decode_temps`]): each decode level is
  /// computed once into a temporary instead of being rebuilt
  /// inline at every test and binding. Saved and restored around
  /// each subject site, so a nested match gets its own entries.
  decode_temps: BTreeMap<String, String>,
  /// Guard substitution for the match arm currently being tested:
  /// pattern binding name → (subject base, access path). While a
  /// guard lowers, a reference to a substituted name emits its access
  /// path instead of an identifier, so the guard folds into the arm
  /// condition (`_t.type === 'Rect' && _t.width > 10`) and the
  /// bindings are only declared inside the arm body. Saved and
  /// restored around each guard (a guard may contain a nested match
  /// with guards of its own).
  guard_paths: BTreeMap<String, (String, Vec<PathSeg>)>,
  /// Scope depth at which the current guard started lowering: a
  /// binding shadowing a substituted name inside the guard (a nested
  /// `let`, match arm, closure parameter, …) suppresses substitution
  /// for that name.
  guard_depth: usize,
  /// The evidence variable (`$h`, `$h1`, …) in scope for the code
  /// being lowered, if any: a function's trailing `$h` parameter, a
  /// `handle` block's handlers constant, or the variable those
  /// shadow. `None` at module top level and inside a function whose
  /// row needs no evidence. Saved and restored around every function
  /// boundary and `handle` (clause bodies keep the outer evidence).
  evidence: Option<String>,
  /// Whether the code being lowered runs inside a generator function
  /// (`function*`): a function whose residual row contains a `ctl`
  /// effect, the handled expression of a `ctl` `handle`, or a closure
  /// performing `ctl`. Only then may lowering emit `yield` /
  /// `yield*`. Saved and restored around every function boundary and
  /// plain arrow (ADR-0016).
  in_gen: bool,
  /// Effect declarations (by key) that declare a `ctl` operation and
  /// appear in the current body's types: a call whose callee row
  /// contains one is a `yield*` in generator context, and a function
  /// whose row contains one emits as a generator (ADR-0016).
  ctl_effect_decls: BTreeSet<togi_types::DeclKey>,
  /// The callee being lowered at a call site: a function name there
  /// receives the evidence as a trailing argument, so it is not
  /// wrapped like a function value (see `evidence_bound_value`).
  callee: Option<ExprId>,
  /// Resolved operation-clause effects per `handle` of the current
  /// body (see `BodyTypes::handle_effects`), by arena index.
  handle_effects: BTreeMap<u32, Vec<(String, String)>>,
  /// The `ctl` operation clauses per `handle` of the current body
  /// (see `BodyTypes::ctl_handle_effects`), by arena index: a handle
  /// listed here lowers with a generator trampoline (ADR-0016).
  ctl_handle_effects: BTreeMap<u32, Vec<(String, String)>>,
  /// Declared parameter counts of the effect operations the current
  /// body names, by expression arena index: an operation used as a
  /// value with no evidence in scope becomes a forwarding arrow
  /// over exactly these parameters plus `$h`.
  operation_arities: BTreeMap<u32, usize>,
  /// Local names for the automatic JSX runtime helpers (`_jsx`,
  /// `_jsxs`, `_Fragment` from `react/jsx-runtime`, ADR-0018), picked
  /// to avoid every user-written name; the used flags record which
  /// helpers this module actually emitted so the import names only
  /// those.
  jsx_helper: String,
  jsxs_helper: String,
  fragment_helper: String,
  jsx_used: bool,
  jsxs_used: bool,
  fragment_used: bool,
  /// Whether returns of the function currently being lowered are
  /// normalised with `?? undefined` (ADR-0015): an exported
  /// function whose return type is a top-level `Option<T>`, so a
  /// `null` arriving from JavaScript never escapes past the
  /// `.d.ts`'s `T | undefined` promise. Cleared inside closures.
  normalize_option_return: bool,
  /// The `#[ensures(...)]` clauses of the function currently being
  /// lowered (ADR-0029), checked at every return; empty outside a
  /// contracted function and inside nested closures/local `fn`s.
  ensures: Vec<togi_hir::ContractClause>,
  /// The return-refinement guards (ADR-0029) of the function currently
  /// being lowered, checked at every return like `ensures`; empty
  /// outside a function with a refined return type.
  refinement_returns: Vec<togi_hir::RefinementGuard>,
  /// The JSX runtime import source (`compilerOptions.jsxImportSource`
  /// of the nearest `tsconfig.json`, ADR-0018), e.g. `preact`.
  jsx_import_source: String,
  /// The name used in contract-violation messages for the function
  /// currently being lowered (ADR-0029).
  contract_fn_name: String,
  /// The self-tail-call plan of the function currently being lowered
  /// (see the module docs), if it qualifies for the `_tco` loop:
  /// tail-position self-calls then assign arguments to these
  /// parameters and `continue` instead of returning a fresh call.
  /// Cleared across every nested closure, local `fn` and `handle`
  /// boundary.
  tco: Option<TcoCtx>,
  /// Test-mode emission (`togi test`, ADR-0032): `#[test]` functions
  /// emit as exported `$test_<name>`.
  test_mode: bool,
  /// `#[derive(Eq)]` shapes of the nominal types appearing in the
  /// current body (ADR-0009), keyed by `(module, name)`: structural
  /// equality reads its fields from here.
  eq_shapes: BTreeMap<(String, String), EqShape>,
}

/// A rebuildable operand path for structural equality: a temporary
/// name with field/index steps applied (each use rebuilds fresh AST).
#[derive(Clone)]
enum EqOperand {
  Name(String),
  Field(Box<Self>, String),
  Index(Box<Self>, usize),
  IndexName(Box<Self>, String),
  /// `<base>.<method>(<arg>)` (a `Map.get(key)` lookup).
  Call(Box<Self>, String, Box<Self>),
}

/// One `#[derive(Eq)]` type's runtime shape for structural equality.
#[derive(Clone)]
enum EqShape {
  /// A struct: fields as `(runtime key, type)`; an empty key is a
  /// one-field newtype whose value is the operand itself.
  /// `generic_params` are the declaration's type parameter names, in
  /// order, for substituting a use's type arguments into the fields.
  Struct {
    generic_params: Vec<String>,
    fields: Vec<(String, togi_types::Type)>,
  },
  /// An enum: the tag key plus variants as `(name, fields)`.
  Enum {
    generic_params: Vec<String>,
    tag: String,
    variants: Vec<(String, Vec<(String, togi_types::Type)>)>,
  },
}

/// A self-tail-call plan: how to recognize a call of the enclosing
/// function and where its arguments land on the next loop iteration.
#[derive(Debug, Clone)]
struct TcoCtx {
  /// The function's source name for a plain or local `fn` (its calls
  /// are bare names); `None` for a method, whose calls are recognized
  /// through the resolved method-call table instead.
  source_name: Option<String>,
  /// The function's JavaScript name.
  js_name: String,
  /// The parameters' JavaScript names, in order: the assignment
  /// targets of a tail self-call (captured before lowering, so a
  /// shadowing `let` at the call site cannot redirect them).
  param_js: Vec<String>,
}

impl<'a> Emitter<'a> {
  /// Loads the resolution side tables for one body item (closures in
  /// the same body share them).
  #[allow(
    clippy::too_many_lines,
    reason = "one load per inference side table, in one pass"
  )]
  fn set_resolved(&mut self, db: &dyn Db, file: SourceFile, item: togi_hir::ItemId) {
    let resolved = togi_hir::resolve_body(db, self.package, file, item);
    self.expr_resolved = resolved
      .exprs
      .into_iter()
      .map(|(id, resolved)| (id.0, resolved))
      .collect();
    self.pattern_resolved = resolved
      .patterns
      .into_iter()
      .map(|(id, resolved)| (id.0, resolved))
      .collect();
    // Inference's final choices override resolution's first
    // candidates for bare variants several enums provide (ADR-0023),
    // and its exhaustive matches drop the runtime throw.
    let types = togi_types::infer_body(db, self.package, file, item);
    for (id, target) in types.expr_ctors {
      self
        .expr_resolved
        .insert(id.0, ResolvedExpr::Constructor(target));
    }
    for (id, info) in types.pattern_ctors {
      self
        .pattern_resolved
        .insert(id.0, ResolvedPattern::Constructor(info));
    }
    self.exhaustive_matches = types
      .exhaustive_matches
      .iter()
      .copied()
      .map(|id| id.0)
      .collect();
    self.propagates = types
      .propagates
      .iter()
      .map(|(id, kind)| (id.0, *kind))
      .collect();
    self.intrinsic_calls = types
      .intrinsic_calls
      .iter()
      .map(|(id, call)| (id.0, call.clone()))
      .collect();
    self.some_payloads = types
      .some_payloads
      .iter()
      .map(|(id, ty)| (id.0, ty.clone()))
      .collect();
    self.decode_calls = types
      .decode_calls
      .iter()
      .map(|(id, ty)| (id.0, ty.clone()))
      .collect();
    self.expr_types = types
      .expr_types
      .iter()
      .map(|(id, ty)| (id.0, ty.clone()))
      .collect();
    self.pattern_types = types
      .pattern_types
      .iter()
      .map(|(id, ty)| (id.0, ty.clone()))
      .collect();
    self.method_calls = types
      .method_calls
      .iter()
      .map(|(id, call)| (id.0, call.clone()))
      .collect();
    self.method_values = types
      .method_values
      .iter()
      .map(|(id, value)| (id.0, value.clone()))
      .collect();
    self.handle_effects = types
      .handle_effects
      .iter()
      .map(|(id, effects)| (id.0, effects.clone()))
      .collect();
    self.ctl_handle_effects = types
      .ctl_handle_effects
      .iter()
      .map(|(id, effects)| (id.0, effects.clone()))
      .collect();
    // The `ctl` effect declarations this body's types mention (and
    // the `ctl` operations it names): a callee whose row contains one
    // is a generator callee.
    self.ctl_effect_decls = BTreeSet::new();
    for ty in self.expr_types.values() {
      if let Some(row) = ty.effect_row() {
        for app in &row.effects {
          if togi_types::effect_has_ctl(db, self.package, &app.decl) {
            self.ctl_effect_decls.insert(app.decl.clone());
          }
        }
      }
    }
    for resolved in self.expr_resolved.values() {
      if let ResolvedExpr::Operation(target) = resolved
        && target.ctl
      {
        self.ctl_effect_decls.insert(togi_types::DeclKey::new(
          target.module.clone(),
          target.effect.clone(),
        ));
      }
    }
    self.load_eq_shapes(db);
    // Declared arities of the operations this body names, for
    // operation values lowered with no evidence in scope.
    self.operation_arities = BTreeMap::new();
    let mut arity_cache: BTreeMap<(String, u32, String), Option<usize>> = BTreeMap::new();
    for (index, resolved) in &self.expr_resolved {
      let ResolvedExpr::Operation(target) = resolved else {
        continue;
      };
      let key = (target.module.clone(), target.item, target.operation.clone());
      let arity = arity_cache.entry(key).or_insert_with(|| {
        let origin = togi_db::package_file(db, self.package, target.module.clone())?;
        let decl = togi_types::effect_decl(db, self.package, origin, togi_hir::ItemId(target.item));
        decl
          .operations
          .iter()
          .find(|operation| operation.name == target.operation)
          .map(|operation| operation.params.len())
      });
      if let Some(arity) = arity {
        self.operation_arities.insert(*index, *arity);
      }
    }
  }

  /// Loads the `#[derive(Eq)]` shapes for the nominal types in the
  /// current body, transitively through their field types
  /// (ADR-0009).
  fn load_eq_shapes(&mut self, db: &dyn Db) {
    self.eq_shapes = BTreeMap::new();
    let mut queue: Vec<togi_types::DeclKey> = Vec::new();
    for ty in self.expr_types.values() {
      collect_nominals(ty, &mut queue, 0);
    }
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    while let Some(decl) = queue.pop() {
      if decl.module == "core" || !seen.insert((decl.module.clone(), decl.name.clone())) {
        continue;
      }
      if let Some(shape) = eq_shape_of(db, self.package, &decl) {
        let mut nested: Vec<togi_types::DeclKey> = Vec::new();
        match &shape {
          EqShape::Struct { fields, .. } =>
            for (_, ty) in fields {
              collect_nominals(ty, &mut nested, 0);
            },
          EqShape::Enum { variants, .. } =>
            for (_, fields) in variants {
              for (_, ty) in fields {
                collect_nominals(ty, &mut nested, 0);
              }
            },
        }
        queue.extend(nested);
        self
          .eq_shapes
          .insert((decl.module.clone(), decl.name.clone()), shape);
      }
    }
  }

  /// The constructor target `id` was classified as, if any.
  fn ctor_of_expr(&self, id: ExprId) -> Option<&ConstructorTarget> {
    match self.expr_resolved.get(&id.0) {
      Some(ResolvedExpr::Constructor(target)) => Some(target),
      _ => None,
    }
  }

  /// The `Never` built-in `id` was classified as (`panic`/`unreachable`).
  fn never_kind_of(&self, id: ExprId) -> Option<NeverKind> {
    match self.expr_resolved.get(&id.0) {
      Some(ResolvedExpr::Never(kind)) => Some(*kind),
      _ => None,
    }
  }

  /// Whether `id` is a call to `panic`/`unreachable`, or a bare use of one
  /// of those names: in both cases it is emitted as a throw statement.
  fn is_never_call(&self, body: &Body, id: ExprId) -> bool {
    match body.exprs.get(id.index()) {
      Some(Expr::Call { callee, .. }) => self.never_kind_of(*callee).is_some(),
      Some(Expr::Name(_)) => self.never_kind_of(id).is_some(),
      _ => false,
    }
  }

  /// Whether `id` must be emitted as a statement and yields no value:
  /// a `return`/`break`/`continue` expression or a `panic`/`unreachable`
  /// call (ADR-0008/0013).
  fn is_never_statement_expr(&self, body: &Body, id: ExprId) -> bool {
    matches!(
      body.exprs.get(id.index()),
      Some(Expr::Return(_) | Expr::Break | Expr::Continue)
    ) || self.is_never_call(body, id)
  }

  /// `throw new Error(message)` for `panic`/`unreachable` (ADR-0013): an
  /// inline throw through the statement sink, never a helper (ADR-0014).
  /// With no message argument the built-in's own name is the message, so
  /// `unreachable()` still throws an `Error`.
  fn throw_statement(
    &self,
    span: Span,
    kind: NeverKind,
    argument: Option<Expression<'a>>,
  ) -> Statement<'a> {
    let default = match kind {
      NeverKind::Panic => "panic",
      NeverKind::Unreachable => "unreachable",
    };
    let message = argument.unwrap_or_else(|| {
      Expression::new_string_literal(span, self.alloc(default), None, &self.builder)
    });
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::from(message));
    let error = Expression::new_new_expression(
      span,
      self.ident_expr(span, "Error"),
      None,
      arguments,
      &self.builder,
    );
    Statement::new_throw_statement(span, error, &self.builder)
  }

  /// Emits a `panic`/`unreachable` call (or bare name) at `id` as a throw
  /// statement into `sink`; returns whether `id` was one. The message
  /// argument is lowered first, so any statements it hoists (a flattened
  /// `match` subject, say) land before the throw.
  fn emit_throw_for_never(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    sink: &mut Vec<Statement<'a>>,
  ) -> bool {
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::Call { callee, args, .. } => {
        let Some(kind) = self.never_kind_of(callee) else {
          return false;
        };
        let argument = args.iter().find_map(|arg| match arg {
          CallArg::Positional(value) => Some(*value),
          _ => None,
        });
        let argument = argument.map(|value| self.lower_expr(body, map, value, sink));
        sink.push(self.throw_statement(span, kind, argument));
        true
      },
      Expr::Name(_) => {
        let Some(kind) = self.never_kind_of(id) else {
          return false;
        };
        sink.push(self.throw_statement(span, kind, None));
        true
      },
      _ => false,
    }
  }

  /// The classification recorded for pattern `id`, if any.
  fn resolved_pattern(&self, id: PatternId) -> Option<&ResolvedPattern> {
    self.pattern_resolved.get(&id.0)
  }

  /// The decode segment a `Some` pattern's payload needs
  /// (ADR-0015): when the payload type may be empty, bindings and
  /// nested tests read the decoded payload, not the raw subject.
  /// An opaque subject (`Unknown`/`Extern`, whose payload type is
  /// unknown) decodes against `Unknown`, marker depths unbounded.
  fn some_decode_seg(&self, pattern: PatternId, target: &ConstructorTarget) -> Option<PathSeg> {
    if target.kind != ConstructorKind::Some {
      return None;
    }
    let inner = self
      .pattern_types
      .get(&pattern.0)
      .and_then(togi_types::Type::option_inner)
      .unwrap_or_else(togi_types::Type::unknown);
    inner.may_be_empty().then_some(PathSeg::DecodeOption(inner))
  }

  /// The cache key of the decode at `path` under `base_js`:
  /// subject and segment spellings joined, payload types printed
  /// in togi syntax.
  fn decode_key(base_js: &str, path: &[PathSeg]) -> String {
    let mut key = String::from(base_js);
    for seg in path {
      key.push('|');
      match seg {
        PathSeg::Key(name) => {
          key.push('k');
          key.push_str(name);
        },
        PathSeg::Index(index) => {
          key.push('i');
          key.push_str(&index.to_string());
        },
        PathSeg::IndexFromEnd(offset) => {
          key.push('e');
          key.push_str(&offset.to_string());
        },
        PathSeg::Slice { start, trailing } => {
          key.push('s');
          key.push_str(&start.to_string());
          key.push(':');
          key.push_str(&trailing.to_string());
        },
        PathSeg::DecodeOption(payload_ty) => {
          key.push('d');
          key.push_str(&payload_ty.to_string());
        },
      }
    }
    key
  }

  /// Declares the decode at the end of `path` (whose last segment
  /// is a [`PathSeg::DecodeOption`]) into `sink` once, unless an
  /// earlier walk for the same subject already did: tests and
  /// bindings then read the temporary instead of rebuilding the
  /// decode chain at every use.
  fn declare_decode_at(
    &mut self,
    span: Span,
    base_js: &str,
    path: &[PathSeg],
    sink: &mut Vec<Statement<'a>>,
  ) {
    let key = Self::decode_key(base_js, path);
    if self.decode_temps.contains_key(&key) {
      return;
    }
    let Some(PathSeg::DecodeOption(payload_ty)) = path.last() else {
      return;
    };
    let payload_ty = payload_ty.clone();
    let prefix: Vec<PathSeg> = path[.. path.len() - 1].to_vec();
    let value =
      self.decode_option_expr(span, &payload_ty, || self.path_expr(span, base_js, &prefix));
    let temp = self.fresh_temp();
    sink.push(self.variable_statement(span, VariableDeclarationKind::Const, &temp, Some(value)));
    self.decode_temps.insert(key, temp);
  }

  /// Walks `pattern` through `path`, declaring a temporary for
  /// every nested-`None` decode level it crosses (see
  /// [`Self::declare_decode_at`]), mirroring the paths
  /// [`Self::emit_pattern_bindings`] and the pattern tests read.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring emit_pattern_bindings"
  )]
  fn declare_decode_temps(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.pattern_range(pattern));
    match body.pattern(pattern).clone() {
      Pattern::Tuple(elements) =>
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          self.declare_decode_temps(body, map, element, base_js, path, sink);
          path.pop();
        },
      Pattern::Array(elements) => {
        let (pre, post, rest_at) = array_layout(&elements);
        for (index, element) in elements.into_iter().enumerate() {
          match element {
            ArrayPatternElement::Pattern(sub) => {
              if rest_at.is_some() && index > pre {
                path.push(PathSeg::IndexFromEnd(post + pre + 1 - index));
              } else {
                path.push(PathSeg::Index(index));
              }
              self.declare_decode_temps(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(Some(sub)) => {
              path.push(PathSeg::Slice {
                start: pre,
                trailing: post,
              });
              self.declare_decode_temps(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      Pattern::Or(alternatives) =>
        for alternative in alternatives {
          let mut alt_path = path.clone();
          self.declare_decode_temps(body, map, alternative, base_js, &mut alt_path, sink);
        },
      Pattern::Record { fields, .. } =>
        for field in fields {
          path.push(PathSeg::Key(field.key));
          self.declare_decode_temps(body, map, field.pattern, base_js, path, sink);
          path.pop();
        },
      Pattern::Identifier { .. } | Pattern::PathVariant { .. } => {
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
            self.declare_decode_at(span, base_js, path, sink);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.declare_decode_temps(body, map, field.pattern, base_js, path, sink);
              path.pop();
            } else {
              self.declare_decode_temps(body, map, field.pattern, base_js, path, sink);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        } else if let Pattern::PathVariant { fields, .. } = body.pattern(pattern).clone()
          && matches!(
            self.resolved_pattern(pattern),
            Some(ResolvedPattern::TypeTest)
          )
          && let Some(first) = fields.first()
        {
          self.declare_decode_temps(body, map, first.pattern, base_js, path, sink);
        }
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => {},
    }
  }

  /// Whether pattern `id` was classified as a constructor pattern.
  fn pattern_is_ctor(&self, id: PatternId) -> bool {
    matches!(
      self.resolved_pattern(id),
      Some(ResolvedPattern::Constructor(_))
    )
  }

  /// Emits a classified constructor as a value: a nullary variant is
  /// its string (or `undefined` for `None`), anything else an inline
  /// arrow (ADR-0020/0021).
  fn ctor_value(
    &self,
    span: Span,
    target: &ConstructorTarget,
    id: Option<ExprId>,
  ) -> Expression<'a> {
    if target.fields.is_empty()
      && matches!(
        target.kind,
        ConstructorKind::Variant | ConstructorKind::None
      )
    {
      match target.kind {
        ConstructorKind::Variant =>
          Expression::new_string_literal(span, self.alloc(&target.name), None, &self.builder),
        _ => self.undefined_expr(span),
      }
    } else {
      let payload_ty = id.and_then(|id| self.some_payloads.get(&id.0).cloned());
      self.lower_constructor_value(span, target, payload_ty.as_ref())
    }
  }

  fn alloc(&self, text: &str) -> &'a str {
    self.builder.allocator().alloc_str(text)
  }

  fn ident(&self, name: &str) -> oxc_str::Ident<'a> {
    oxc_str::Ident::from_str_in(name, &self.builder)
  }

  fn ident_expr(&self, span: Span, js_name: &str) -> Expression<'a> {
    Expression::new_identifier(span, self.ident(js_name), &self.builder)
  }

  /// A fresh temporary (`_t0`, `_t1`, …) that no user name collides with.
  fn fresh_temp(&mut self) -> String {
    loop {
      let candidate = format!("_t{}", self.temp_counter);
      self.temp_counter += 1;
      if !self.all_user_names.contains(&candidate) {
        return candidate;
      }
    }
  }

  /// The next evidence variable name after `base` (`$h` for none,
  /// `$h1` after `$h`, and so on), skipping every name the user wrote
  /// and every name already declared in an enclosing scope.
  fn evidence_name_after(&self, base: Option<&str>) -> String {
    let mut suffix = base.map_or(0_u32, |current| {
      current
        .strip_prefix("$h")
        .and_then(|digits| digits.parse::<u32>().ok())
        .map_or(1, |n| n + 1)
    });
    loop {
      let candidate = if suffix == 0 {
        "$h".to_owned()
      } else {
        format!("$h{suffix}")
      };
      let taken = self.all_user_names.contains(&candidate)
        || self
          .scopes
          .iter()
          .any(|scope| scope.js_names.contains(&candidate));
      if !taken && Some(candidate.as_str()) != base {
        return candidate;
      }
      suffix += 1;
    }
  }

  /// Whether `id`'s (pruned) type is a function whose row contains
  /// a handled effect or an effect variable.
  fn expr_needs_evidence(&self, id: ExprId) -> bool {
    self
      .expr_types
      .get(&id.0)
      .and_then(togi_types::Type::effect_row)
      .is_some_and(|row| row_needs_evidence(&row))
  }

  /// Whether the function `id` names needs the evidence argument at
  /// a call: its (pruned) type's row contains a handled effect or an
  /// effect variable. Operation callees are excluded — performing
  /// one is the `$h.Effect.op(…)` member call itself, which takes no
  /// trailing argument.
  fn callee_needs_evidence(&self, id: ExprId) -> bool {
    !matches!(
      self.expr_resolved.get(&id.0),
      Some(ResolvedExpr::Operation(_))
    ) && self.expr_needs_evidence(id)
  }

  /// Whether `row` contains an effect this body knows declares a
  /// `ctl` operation (ADR-0016).
  fn row_has_ctl(&self, row: &togi_types::EffectRow) -> bool {
    row
      .effects
      .iter()
      .any(|app| self.ctl_effect_decls.contains(&app.decl))
  }

  /// Whether the function `id` names is a generator function: its
  /// type's row contains a `ctl` effect, so calling it in generator
  /// context is a `yield*` delegation (ADR-0016). Operation callees
  /// are excluded — performing one yields a tagged request directly.
  fn callee_is_gen(&self, id: ExprId) -> bool {
    !matches!(
      self.expr_resolved.get(&id.0),
      Some(ResolvedExpr::Operation(_))
    ) && self
      .expr_types
      .get(&id.0)
      .and_then(togi_types::Type::effect_row)
      .is_some_and(|row| self.row_has_ctl(&row))
  }

  /// Whether `id`'s type is a function whose row contains a `ctl`
  /// effect (a closure performing `ctl` emits as a generator function
  /// expression, ADR-0016).
  fn expr_performs_ctl(&self, id: ExprId) -> bool {
    self
      .expr_types
      .get(&id.0)
      .and_then(togi_types::Type::effect_row)
      .is_some_and(|row| self.row_has_ctl(&row))
  }

  /// The current evidence variable as an expression, or `undefined`
  /// where none is in scope (a checked program performs no effect
  /// there, so a callee that ignores the argument stays correct).
  fn evidence_argument(&self, span: Span) -> Expression<'a> {
    self.evidence.as_ref().map_or_else(
      || self.undefined_expr(span),
      |name| self.ident_expr(span, name),
    )
  }

  /// Appends the evidence argument to a lowered argument list when
  /// the callee needs it.
  fn append_evidence_argument(
    &self,
    span: Span,
    arguments: &mut ArenaVec<'a, Argument<'a>>,
    needs: bool,
  ) {
    if needs {
      let argument = self.evidence_argument(span);
      arguments.push(Argument::from(argument));
    }
  }

  /// `$evidence.Effect.operation` as a member expression.
  fn operation_member_expr(
    &self,
    span: Span,
    target: &togi_hir::OperationTarget,
    evidence: &str,
  ) -> Expression<'a> {
    let effect = self.member_expr(span, self.ident_expr(span, evidence), &target.effect);
    self.member_expr(span, effect, &target.operation)
  }

  /// `yield <argument>` (or `yield*` when `delegate`): a generator
  /// suspension (ADR-0016).
  fn yield_expr(&self, span: Span, delegate: bool, argument: Expression<'a>) -> Expression<'a> {
    Expression::new_yield_expression(span, delegate, Some(argument), &self.builder)
  }

  /// A call to a generator callee in generator context delegates to
  /// it (`yield* callee(…)`, ADR-0016); anywhere else the plain call
  /// stands.
  fn delegate_if_gen(&self, span: Span, callee: ExprId, call: Expression<'a>) -> Expression<'a> {
    if self.in_gen && self.callee_is_gen(callee) {
      self.yield_expr(span, true, call)
    } else {
      call
    }
  }

  /// A `ctl` operation call in generator context: `yield { effect:
  /// 'Ask', op: 'ask', args: […] }`, the tagged request the enclosing
  /// `handle` trampoline drives (ADR-0016). Arguments lower exactly
  /// as a call's, into the request array.
  fn ctl_request_expr(
    &mut self,
    span: Span,
    target: &togi_hir::OperationTarget,
    args: &[CallArg],
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let mut elements = ArenaVec::new_in(&self.builder);
    for arg in args {
      match arg {
        CallArg::Positional(value) | CallArg::Named { value, .. } => {
          let lowered = self.lower_expr(body, map, *value, sink);
          elements.push(ArrayExpressionElement::from(lowered));
        },
        CallArg::Spread(value) => {
          let lowered = self.lower_expr(body, map, *value, sink);
          elements.push(ArrayExpressionElement::new_spread_element(
            span,
            lowered,
            &self.builder,
          ));
        },
      }
    }
    let request_args = Expression::new_array_expression(span, elements, &self.builder);
    let mut properties = ArenaVec::new_in(&self.builder);
    properties.push(self.field_property(
      span,
      "effect",
      Expression::new_string_literal(span, self.alloc(&target.effect), None, &self.builder),
    ));
    properties.push(self.field_property(
      span,
      "op",
      Expression::new_string_literal(span, self.alloc(&target.operation), None, &self.builder),
    ));
    properties.push(self.field_property(span, "args", request_args));
    let request = Expression::new_object_expression(span, properties, &self.builder);
    self.yield_expr(span, false, request)
  }

  /// An effect operation as a value: the handler function itself
  /// (`$h.Log.log`) where evidence is in scope; with none in scope,
  /// a forwarding arrow over the operation's parameters plus a
  /// trailing `$h` parameter, so a later effectful call can supply
  /// the evidence.
  fn operation_expr(
    &mut self,
    span: Span,
    id: ExprId,
    target: &togi_hir::OperationTarget,
  ) -> Expression<'a> {
    if let Some(evidence) = self.evidence.clone() {
      return self.operation_member_expr(span, target, &evidence);
    }
    let Some(&arity) = self.operation_arities.get(&id.0) else {
      return self.operation_member_expr(span, target, "$h");
    };
    let mut names: Vec<String> = (0 .. arity).map(|_| self.fresh_temp()).collect();
    let evidence = self.evidence_name_after(None);
    names.push(evidence.clone());
    let formal = self.formal_params(&names, &[], span);
    let arguments: Vec<Expression<'a>> = names[.. arity]
      .iter()
      .map(|name| self.ident_expr(span, name))
      .collect();
    let callee = self.operation_member_expr(span, target, &evidence);
    let call = self.call_expr(span, callee, arguments);
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(call),
      &self.builder,
    )
  }

  /// Pushes the scope owning a new JavaScript block (the caller wraps
  /// the emitted statements in braces, or a function body starts).
  fn push_scope(&mut self) {
    self.scopes.push(Scope {
      js_block: true,
      ..Scope::default()
    });
  }

  /// Pushes a logical togi block scope whose declarations are flattened
  /// into the enclosing JavaScript block (no new braces): bindings are
  /// scoped for name lookup, but their JavaScript names stay reserved
  /// in the enclosing block (see `bind_here`).
  fn push_inline_scope(&mut self) {
    self.scopes.push(Scope::default());
  }

  fn pop_scope(&mut self) {
    self.scopes.pop();
  }

  /// Binds `name` in the innermost scope; returns its JavaScript name.
  fn bind_here(&mut self, name: &str) -> String {
    self.bind_here_inner(name, false)
  }

  /// Binds a plain `let` (whose initializer was already lowered
  /// against the enclosing scopes). When an enclosing scope binds
  /// `name` to the same JavaScript name, this binding must rename
  /// even across a JavaScript block boundary: a nested block's
  /// `const name = …name…` would otherwise shadow the outer binding
  /// for the whole block and read it in its temporal dead zone
  /// (`fn bump(x) { let y = if c { let x = x + 1; … } … }`).
  /// Parameters and pattern extractions need no such rename: they
  /// have no initializer referencing the outer binding.
  fn bind_let_here(&mut self, name: &str) -> String {
    let shadowed = self
      .scopes
      .iter()
      .rev()
      .skip(1)
      .any(|scope| scope.map.get(name).is_some_and(|js| js == name));
    self.bind_here_inner(name, shadowed)
  }

  /// The name must be free in the whole enclosing JavaScript block —
  /// flattened inline blocks declare into it too, so every scope out
  /// to (and including) the owning `js_block` scope counts, and the
  /// chosen name is recorded there so it stays reserved after inline
  /// scopes pop. Without this a `let` shadowing a match-pattern
  /// binding inside its arm block (or a parameter inside a flattened
  /// block expression) redeclared the same JavaScript name.
  fn bind_here_inner(&mut self, name: &str, shadowed_outer: bool) -> String {
    if self.scopes.is_empty() {
      return name.to_owned();
    }
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for scope in self.scopes.iter().rev() {
      taken.extend(scope.js_names.iter().cloned());
      if scope.js_block {
        break;
      }
    }
    let js = if taken.contains(name) || shadowed_outer {
      let mut suffix = 1_u32;
      loop {
        let candidate = format!("{name}${suffix}");
        if !taken.contains(&candidate) && !self.all_user_names.contains(&candidate) {
          break candidate;
        }
        suffix += 1;
      }
    } else {
      name.to_owned()
    };
    let block_index = self
      .scopes
      .iter()
      .rposition(|scope| scope.js_block)
      .unwrap_or(0);
    if let Some(scope) = self.scopes.last_mut() {
      scope.js_names.insert(js.clone());
      scope.map.insert(name.to_owned(), js.clone());
    }
    if let Some(scope) = self.scopes.get_mut(block_index) {
      scope.js_names.insert(js.clone());
    }
    js
  }

  fn lookup(&self, name: &str) -> String {
    self
      .scopes
      .iter()
      .rev()
      .find_map(|scope| scope.map.get(name).cloned())
      .unwrap_or_else(|| name.to_owned())
  }

  fn variable_statement(
    &self,
    span: Span,
    kind: VariableDeclarationKind,
    js_name: &str,
    init: Option<Expression<'a>>,
  ) -> Statement<'a> {
    let binding = BindingPattern::new_binding_identifier(span, self.ident(js_name), &self.builder);
    let mut declarations = ArenaVec::new_in(&self.builder);
    declarations.push(oxc_ast::ast::VariableDeclarator::new(
      span,
      binding,
      None,
      init,
      false,
      &self.builder,
    ));
    Statement::new_variable_declaration(span, kind, declarations, false, &self.builder)
  }

  fn declare_temp(&self, span: Span, js_name: &str) -> Statement<'a> {
    self.variable_statement(span, VariableDeclarationKind::Let, js_name, None)
  }

  fn expr_statement(&self, span: Span, expr: Expression<'a>) -> Statement<'a> {
    Statement::new_expression_statement(span, expr, &self.builder)
  }

  fn assign_to(&self, span: Span, js_name: &str, value: Expression<'a>) -> Statement<'a> {
    let target = AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
      IdentifierReference::boxed(span, self.ident(js_name), &self.builder),
    ));
    self.expr_statement(
      span,
      Expression::new_assignment_expression(
        span,
        AssignmentOperator::Assign,
        target,
        value,
        &self.builder,
      ),
    )
  }

  /// A boxed block statement body (a `try` block or `catch` clause
  /// body, which take the block directly rather than as a statement).
  fn block_boxed(
    &self,
    span: Span,
    statements: Vec<Statement<'a>>,
  ) -> oxc_allocator::ArenaBox<'a, oxc_ast::ast::BlockStatement<'a>> {
    let mut body = ArenaVec::new_in(&self.builder);
    for statement in statements {
      body.push(statement);
    }
    oxc_ast::ast::BlockStatement::boxed(span, body, &self.builder)
  }

  fn block_statement(&self, span: Span, statements: Vec<Statement<'a>>) -> Statement<'a> {
    let mut body = ArenaVec::new_in(&self.builder);
    for statement in statements {
      body.push(statement);
    }
    Statement::new_block_statement(span, body, &self.builder)
  }

  /// The `else` counterpart of a branch's statements: a branch that is
  /// a single `if` stays an `if`, so chains print as `else if` rather
  /// than `else { if … }`; anything else keeps its block. A single
  /// statement carries no hoisted declarations (those would precede
  /// the `if` in the branch sink), so unwrapping cannot change which
  /// scope a declaration lands in.
  fn else_statement(&self, span: Span, mut statements: Vec<Statement<'a>>) -> Statement<'a> {
    if let [Statement::IfStatement(_)] = statements.as_slice() {
      return statements
        .pop()
        .expect("else_statement unwraps a verified single statement");
    }
    self.block_statement(span, statements)
  }

  fn function_body_boxed(
    &self,
    span: Span,
    statements: Vec<Statement<'a>>,
  ) -> oxc_allocator::ArenaBox<'a, FunctionBody<'a>> {
    let mut body = ArenaVec::new_in(&self.builder);
    for statement in statements {
      body.push(statement);
    }
    FunctionBody::boxed(span, ArenaVec::new_in(&self.builder), body, &self.builder)
  }

  fn formal_params(
    &self,
    js_names: &[String],
    ranges: &[TextRange],
    fallback: Span,
  ) -> oxc_allocator::ArenaBox<'a, FormalParameters<'a>> {
    let mut formal = ArenaVec::new_in(&self.builder);
    for (index, js_name) in js_names.iter().enumerate() {
      let param_span = ranges.get(index).copied().map_or(fallback, span_of);
      let pattern =
        BindingPattern::new_binding_identifier(param_span, self.ident(js_name), &self.builder);
      formal.push(FormalParameter::new_plain(fallback, pattern, &self.builder));
    }
    FormalParameters::boxed(
      fallback,
      FormalParameterKind::UniqueFormalParameters,
      formal,
      None,
      &self.builder,
    )
  }

  /// Pre-binds a statement list's local `fn` names in the innermost
  /// scope (ticket 04 hoisting): references before the declaration
  /// line — and recursive or sibling references inside the bodies —
  /// resolve to the nested `function` declaration's JavaScript name.
  fn pre_bind_local_fns(&mut self, statements: &[HirStatement]) {
    for statement in statements {
      if let HirStatement::LocalFn { name, .. } = statement {
        self.bind_here(name);
      }
    }
  }

  /// Whether `pattern` maps 1:1 onto a JavaScript destructuring
  /// parameter: record fields, tuples (and arrays without a
  /// mid-pattern rest), nesting of those, a multi-field struct
  /// pattern's fields by key, and a newtype struct's payload — with
  /// no type tests, tag tests, literals or or-patterns. Wildcards
  /// are only destructurable as tuple/array elisions (handled by
  /// the parent pattern), never as a whole parameter.
  fn pattern_destructurable(&self, body: &Body, pattern: PatternId, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, .. } =>
        name != "_" && !name.is_empty() && !self.pattern_is_ctor(pattern),
      Pattern::Identifier { name, .. } =>
        if self.pattern_is_ctor(pattern) {
          self.ctor_pattern_destructurable(body, pattern, depth)
        } else {
          name != "_" && !name.is_empty()
        },
      Pattern::Tuple(elements) => elements.into_iter().all(|element| {
        matches!(body.pattern(element), Pattern::Wildcard | Pattern::Rest)
          || self.pattern_destructurable(body, element, depth + 1)
      }),
      Pattern::Array(elements) => {
        let last = elements.len().saturating_sub(1);
        elements
          .into_iter()
          .enumerate()
          .all(|(index, element)| match element {
            ArrayPatternElement::Pattern(sub) =>
              matches!(body.pattern(sub), Pattern::Wildcard)
                || self.pattern_destructurable(body, sub, depth + 1),
            ArrayPatternElement::Rest(Some(sub)) =>
              index == last && self.pattern_destructurable(body, sub, depth + 1),
            ArrayPatternElement::Rest(None) => index == last,
          })
      },
      Pattern::Record { fields, .. } => fields
        .into_iter()
        .all(|field| self.pattern_destructurable(body, field.pattern, depth + 1)),
      Pattern::PathVariant { .. } => self.ctor_pattern_destructurable(body, pattern, depth),
      Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Or(_)
      | Pattern::Range { .. }
      | Pattern::Literal(_)
      | Pattern::Unsupported { .. } => false,
    }
  }

  /// The struct-pattern arm of `pattern_destructurable`.
  fn ctor_pattern_destructurable(&self, body: &Body, pattern: PatternId, depth: usize) -> bool {
    let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() else {
      return false;
    };
    if info.target.kind != ConstructorKind::Struct {
      return false;
    }
    let is_newtype = info.target.fields.len() == 1 && info.target.fields[0].is_none();
    if is_newtype {
      return info
        .fields
        .first()
        .is_some_and(|field| self.pattern_destructurable(body, field.pattern, depth + 1));
    }
    info.fields.iter().all(|field| {
      field.key.is_some() && self.pattern_destructurable(body, field.pattern, depth + 1)
    })
  }

  /// The JavaScript destructuring pattern for a pattern
  /// `pattern_destructurable` admitted, binding every leaf in the
  /// current scope. `None` when the pattern is not destructurable
  /// after all (the caller keeps the prologue).
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring pattern_destructurable"
  )]
  fn destructure_pattern(
    &mut self,
    body: &Body,
    pattern: PatternId,
    span: Span,
    depth: usize,
  ) -> Option<BindingPattern<'a>> {
    if depth > 512 {
      return None;
    }
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, .. } | Pattern::Identifier { name, .. }
        if !self.pattern_is_ctor(pattern) =>
      {
        let js = self.bind_here(&name);
        Some(BindingPattern::new_binding_identifier(
          span,
          self.ident(&js),
          &self.builder,
        ))
      },
      Pattern::Tuple(elements) => {
        let mut lowered = ArenaVec::new_in(&self.builder);
        for element in elements {
          if matches!(body.pattern(element), Pattern::Wildcard | Pattern::Rest) {
            lowered.push(oxc_ast::ast::ArrayPatternElement::new_elision(
              span,
              &self.builder,
            ));
          } else {
            lowered.push(
              self
                .destructure_pattern(body, element, span, depth + 1)?
                .into(),
            );
          }
        }
        Some(BindingPattern::new_array_pattern(
          span,
          lowered,
          None,
          &self.builder,
        ))
      },
      Pattern::Array(elements) => {
        let mut lowered = ArenaVec::new_in(&self.builder);
        let mut rest = None;
        for element in elements {
          match element {
            ArrayPatternElement::Pattern(sub) =>
              if matches!(body.pattern(sub), Pattern::Wildcard) {
                lowered.push(oxc_ast::ast::ArrayPatternElement::new_elision(
                  span,
                  &self.builder,
                ));
              } else {
                lowered.push(self.destructure_pattern(body, sub, span, depth + 1)?.into());
              },
            ArrayPatternElement::Rest(Some(sub)) => {
              let argument = self.destructure_pattern(body, sub, span, depth + 1)?;
              rest = Some(oxc_ast::ast::BindingRestElement::boxed(
                span,
                argument,
                &self.builder,
              ));
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
        Some(BindingPattern::new_array_pattern(
          span,
          lowered,
          rest,
          &self.builder,
        ))
      },
      Pattern::Record { fields, .. } => {
        let fields: Vec<(String, PatternId)> = fields
          .into_iter()
          .map(|field| (field.key, field.pattern))
          .collect();
        self.object_destructure(body, span, &fields, depth)
      },
      Pattern::Identifier { .. } | Pattern::PathVariant { .. } => {
        let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned()
        else {
          return None;
        };
        if info.target.kind != ConstructorKind::Struct {
          return None;
        }
        let is_newtype = info.target.fields.len() == 1 && info.target.fields[0].is_none();
        if is_newtype {
          let first = info.fields.first()?;
          self.destructure_pattern(body, first.pattern, span, depth + 1)
        } else {
          let fields: Vec<(String, PatternId)> = info
            .fields
            .iter()
            .filter_map(|field| field.key.clone().map(|key| (key, field.pattern)))
            .collect();
          if fields.len() != info.fields.len() {
            return None;
          }
          self.object_destructure(body, span, &fields, depth)
        }
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Or(_)
      | Pattern::Range { .. }
      | Pattern::Literal(_)
      | Pattern::Unsupported { .. } => None,
    }
  }

  /// An object destructuring pattern over `(key, sub-pattern)` pairs.
  fn object_destructure(
    &mut self,
    body: &Body,
    span: Span,
    fields: &[(String, PatternId)],
    depth: usize,
  ) -> Option<BindingPattern<'a>> {
    let mut properties = ArenaVec::new_in(&self.builder);
    for (key, sub) in fields {
      let value = self.destructure_pattern(body, *sub, span, depth + 1)?;
      let shorthand = is_valid_ident(key)
        && matches!(&value, BindingPattern::BindingIdentifier(id) if id.name.as_str() == key.as_str());
      let prop_key = if is_valid_ident(key) {
        PropertyKey::new_static_identifier(span, self.ident(key), &self.builder)
      } else {
        PropertyKey::new_static_string_literal(span, self.alloc(key), None, &self.builder)
      };
      properties.push(oxc_ast::ast::BindingProperty::new(
        span,
        prop_key,
        value,
        shorthand,
        &self.builder,
      ));
    }
    Some(BindingPattern::new_object_pattern(
      span,
      properties,
      None,
      &self.builder,
    ))
  }

  /// Binds the parameters and builds their formal-parameter list.
  /// A pattern parameter that maps 1:1 onto a JavaScript
  /// destructuring pattern is emitted as one (and its synthetic
  /// prologue `let` in `statements` is reported in the returned
  /// skip set); every other parameter binds its (possibly fresh
  /// `$param<index>`) name plainly and keeps the prologue. When
  /// `evidence_param` is given, it is appended as a trailing plain
  /// parameter and reserved in the current scope (evidence passing,
  /// ADR-0007).
  fn bind_and_formal_params(
    &mut self,
    params: &[Param],
    ranges: &[TextRange],
    fallback: Span,
    body: &Body,
    statements: &[HirStatement],
    evidence_param: Option<&str>,
  ) -> (
    oxc_allocator::ArenaBox<'a, FormalParameters<'a>>,
    BTreeSet<usize>,
  ) {
    let mut formal = ArenaVec::new_in(&self.builder);
    let mut converted: Vec<(PatternId, String)> = Vec::new();
    for (index, param) in params.iter().enumerate() {
      let param_span = ranges.get(index).copied().map_or(fallback, span_of);
      let mut destructured = None;
      if let Some(pattern) = param.pattern
        && self.pattern_destructurable(body, pattern, 0)
      {
        destructured = self.destructure_pattern(body, pattern, param_span, 0);
        if destructured.is_some() {
          converted.push((pattern, param.name.clone()));
        }
      }
      let binding = if let Some(pattern) = destructured {
        pattern
      } else {
        let js = self.bind_here(&param.name);
        BindingPattern::new_binding_identifier(param_span, self.ident(&js), &self.builder)
      };
      formal.push(FormalParameter::new_plain(fallback, binding, &self.builder));
    }
    if let Some(evidence) = evidence_param {
      let binding =
        BindingPattern::new_binding_identifier(fallback, self.ident(evidence), &self.builder);
      formal.push(FormalParameter::new_plain(fallback, binding, &self.builder));
      if let Some(scope) = self.scopes.last_mut() {
        scope.js_names.insert(evidence.to_owned());
      }
    }
    let mut skip = BTreeSet::new();
    if !converted.is_empty() {
      for (statement_index, statement) in statements.iter().enumerate() {
        if let HirStatement::Let { pattern, init, .. } = statement {
          let from_param = matches!(body.exprs.get(init.index()), Some(Expr::Name(name)) if converted.iter().any(|(converted_pattern, param_name)| converted_pattern == pattern && param_name == name));
          if from_param {
            skip.insert(statement_index);
          }
        }
      }
    }
    (
      FormalParameters::boxed(
        fallback,
        FormalParameterKind::UniqueFormalParameters,
        formal,
        None,
        &self.builder,
      ),
      skip,
    )
  }

  #[allow(
    clippy::too_many_arguments,
    reason = "the function parts bundled like the other lowering helpers"
  )]
  fn lower_function(
    &mut self,
    item: &togi_hir::FnItem,
    tree: &togi_hir::ModuleItemTree,
    body: &Body,
    map: &BodySourceMap,
    tree_map: &ModuleItemTreeSourceMap,
    needs_evidence: bool,
    is_gen: bool,
  ) -> Statement<'a> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    // A module-level function (methods included) cannot capture
    // evidence lexically (there is none at module scope), so an
    // effectful row takes the trailing `$h` parameter (ADR-0007).
    let evidence_param = needs_evidence.then(|| self.evidence_name_after(None));
    self.push_scope();
    let (params, skip) = self.bind_and_formal_params(
      &body.params,
      &map.param_ranges,
      span,
      body,
      &body.statements,
      evidence_param.as_deref(),
    );
    let saved_evidence = self.evidence.clone();
    self.evidence = evidence_param;
    // In test mode a `#[test]` function emits as `$test_<name>`
    // (ADR-0032); everywhere else it keeps its ordinary name.
    let is_test_fn = self.test_mode && item.is_test;
    let fn_js_name = if is_test_fn {
      format!("$test_{}", item.name)
    } else {
      item.js_name()
    };
    // A contracted function never takes the tail-call loop: its
    // requires must run once at entry and its ensures at every real
    // return, neither of which the loop preserves (ADR-0029).
    let has_contracts =
      !body.requires.is_empty() || !body.ensures.is_empty() || !body.refinements.is_empty();
    let tco_ctx = if body_contains_await(body) || has_contracts || is_gen {
      None
    } else {
      let param_js: Vec<String> = body
        .params
        .iter()
        .map(|param| self.lookup(&param.name))
        .collect();
      let candidate = TcoCtx {
        source_name: (!item.is_method()).then(|| item.name.clone()),
        js_name: fn_js_name.clone(),
        param_js,
      };
      self.plan_tail_call(&candidate, body, &body.params, &body.statements, body.tail)
    };
    let saved_tco = self.tco.clone();
    self.tco.clone_from(&tco_ctx);
    let saved_ensures = std::mem::replace(&mut self.ensures, body.ensures.clone());
    let returns = return_refinements(body);
    let saved_refinements = std::mem::replace(&mut self.refinement_returns, returns);
    let saved_fn_name = std::mem::replace(&mut self.contract_fn_name, item.name.clone());
    let saved_gen = self.in_gen;
    self.in_gen = is_gen;
    let mut statements = Vec::new();
    self.emit_requires(body, map, &mut statements);
    self.emit_refinement_params(body, map, &mut statements);
    self.emit_body_contents(
      body,
      map,
      &body.statements,
      body.tail,
      &skip,
      &mut statements,
    );
    self.in_gen = saved_gen;
    self.evidence = saved_evidence;
    self.tco = saved_tco;
    self.ensures = saved_ensures;
    self.refinement_returns = saved_refinements;
    self.contract_fn_name = saved_fn_name;
    self.pop_scope();
    let statements = if tco_ctx.is_some() {
      vec![self.wrap_tco_loop(span, statements)]
    } else {
      statements
    };
    let function_body = self.function_body_boxed(span, statements);
    let id = oxc_ast::ast::BindingIdentifier::new(
      item_map.name.map_or(span, span_of),
      self.ident(&fn_js_name),
      &self.builder,
    );
    let declaration = Declaration::new_function_declaration(
      span,
      FunctionType::FunctionDeclaration,
      Some(id),
      is_gen,
      body_contains_await(body),
      false,
      None,
      None,
      params,
      None,
      Some(function_body),
      &self.builder,
    );
    if item.is_exported_value(tree) || is_test_fn {
      let export = ModuleDeclaration::new_export_declaration(span, declaration, &self.builder);
      Statement::from(export)
    } else {
      Statement::from(declaration)
    }
  }

  /// The expansion table of the `.tg` module `source` names from this
  /// module, or `None` when it is not a relative togi specifier (or the
  /// file is not in the package, which module resolution has already
  /// diagnosed, so emission never runs).
  fn target_exports(&self, db: &dyn Db, source: &str) -> Option<togi_hir::ModuleExports> {
    let target_path = togi_hir::resolve_togi_specifier(&self.from_path, source)?;
    let target = togi_db::package_file(db, self.package, target_path)?;
    Some(togi_hir::module_exports(db, self.package, target))
  }

  fn module_export_name(&self, span: Span, name: &str) -> ModuleExportName<'a> {
    if is_valid_ident(name) {
      ModuleExportName::new_identifier_name(span, self.ident(name), &self.builder)
    } else {
      ModuleExportName::new_string_literal(span, self.alloc(name), None, &self.builder)
    }
  }

  fn binding_identifier(&self, span: Span, name: &str) -> oxc_ast::ast::BindingIdentifier<'a> {
    oxc_ast::ast::BindingIdentifier::new(span, self.ident(name), &self.builder)
  }

  fn source_literal(&self, span: Span, source: &str) -> oxc_ast::ast::StringLiteral<'a> {
    oxc_ast::ast::StringLiteral::new(
      span,
      self.alloc(&togi_hir::rewrite_specifier(source)),
      None,
      &self.builder,
    )
  }

  /// `import { jsx as _jsx, … } from 'react/jsx-runtime'`: the
  /// automatic JSX runtime import (ADR-0018), naming only the helpers
  /// this module's JSX actually used, or `None` when it used none.
  fn jsx_import_statement(&self) -> Option<Statement<'a>> {
    if !self.jsx_used && !self.jsxs_used && !self.fragment_used {
      return None;
    }
    let span = Span::new(0, 0);
    let mut specifiers = ArenaVec::new_in(&self.builder);
    for (exported, local, used) in [
      ("jsx", &self.jsx_helper, self.jsx_used),
      ("jsxs", &self.jsxs_helper, self.jsxs_used),
      ("Fragment", &self.fragment_helper, self.fragment_used),
    ] {
      if !used {
        continue;
      }
      specifiers.push(ImportDeclarationSpecifier::new_import_specifier(
        span,
        self.module_export_name(span, exported),
        self.binding_identifier(span, local),
        ImportOrExportKind::Value,
        &self.builder,
      ));
    }
    let runtime = format!("{}/jsx-runtime", self.jsx_import_source);
    let declaration = ModuleDeclaration::new_import_declaration(
      span,
      Some(specifiers),
      self.source_literal(span, &runtime),
      None,
      None,
      ImportOrExportKind::Value,
      &self.builder,
    );
    Some(Statement::from(declaration))
  }

  /// `import { Type$name, … } from '<declaring module>'` for the
  /// cross-module methods this module references.
  fn method_import_statement(&self, module: &str, names: &BTreeSet<String>) -> Statement<'a> {
    let span = Span::new(0, 0);
    let mut specifiers = ArenaVec::new_in(&self.builder);
    for name in names {
      let specifier = ImportDeclarationSpecifier::new_import_specifier(
        span,
        self.module_export_name(span, name),
        self.binding_identifier(span, name),
        ImportOrExportKind::Value,
        &self.builder,
      );
      specifiers.push(specifier);
    }
    let specifier = relative_method_specifier(&self.from_path, module);
    let declaration = ModuleDeclaration::new_import_declaration(
      span,
      Some(specifiers),
      self.source_literal(span, &specifier),
      None,
      None,
      ImportOrExportKind::Value,
      &self.builder,
    );
    Statement::from(declaration)
  }

  /// The function expression for a method's JavaScript name,
  /// registering a cross-module import when the method lives in
  /// another module.
  fn method_fn_expr(&mut self, span: Span, js_name: &str, module: &str) -> Expression<'a> {
    if module != self.from_path {
      self
        .method_imports
        .entry(module.to_owned())
        .or_default()
        .insert(js_name.to_owned());
    }
    self.ident_expr(span, js_name)
  }

  /// Whether `imported` from the `.tg` module `source` names an
  /// effect operation (following re-exports to its declaring effect):
  /// operations are togi-level values with no JavaScript export —
  /// performing one is `$h.Effect.op(…)`, never a call of an imported
  /// binding — so import and re-export specifiers naming them are
  /// erased like type-only names.
  fn export_is_operation(&self, db: &dyn Db, source: &str, imported: &str) -> bool {
    let Some(target_path) = togi_hir::resolve_togi_specifier(&self.from_path, source) else {
      return false;
    };
    let Some(target) = togi_db::package_file(db, self.package, target_path) else {
      return false;
    };
    let Some((origin_file, origin_name)) = togi_types::signatures::export_origin(
      db,
      self.package,
      target,
      imported,
      &mut BTreeSet::new(),
    ) else {
      return false;
    };
    let tree = togi_hir::module_item_tree(db, origin_file);
    tree.items.iter().any(|item| {
      matches!(item, Item::Effect(effect) if effect.operations.iter().any(|operation| operation.name == origin_name))
    })
  }

  /// `import … from '…'`: relative `.tg` specifiers rewritten to `.js`,
  /// everything else passed through (ADR-0031). A binding of a `.tg`
  /// module is kept only when it names a JavaScript value there and is
  /// used as a value here; type-only imports are erased.
  fn lower_import(
    &self,
    db: &dyn Db,
    item: &togi_hir::ImportItem,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Option<Statement<'a>> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    let source = item.source.as_ref()?;
    let source_span = item_map.source.map_or(span, span_of);
    let target_exports = self.target_exports(db, source);
    let side_effect_only = item.bindings.is_empty();
    let mut specifiers = ArenaVec::new_in(&self.builder);
    for (binding, range) in item.bindings.iter().zip(&item_map.imports) {
      let binding_span = span_of(*range);
      let keep = match (&target_exports, binding.kind) {
        (None, _) => true,
        (Some(_), togi_hir::ImportBindingKind::Namespace) =>
          self.used_names.contains(&binding.local),
        (Some(exports), togi_hir::ImportBindingKind::Default) =>
          exports.exports_value("default") && self.used_names.contains(&binding.local),
        (Some(exports), togi_hir::ImportBindingKind::Named) =>
          exports.exports_value(&binding.imported)
            && self.used_names.contains(&binding.local)
            && !self.export_is_operation(db, source, &binding.imported),
      };
      if !keep {
        continue;
      }
      let local_js = self.lookup(&binding.local);
      let specifier = match binding.kind {
        togi_hir::ImportBindingKind::Default =>
          ImportDeclarationSpecifier::new_import_default_specifier(
            binding_span,
            self.binding_identifier(binding_span, &local_js),
            &self.builder,
          ),
        togi_hir::ImportBindingKind::Namespace =>
          ImportDeclarationSpecifier::new_import_namespace_specifier(
            binding_span,
            self.binding_identifier(binding_span, &local_js),
            &self.builder,
          ),
        togi_hir::ImportBindingKind::Named => ImportDeclarationSpecifier::new_import_specifier(
          binding_span,
          self.module_export_name(binding_span, &binding.imported),
          self.binding_identifier(binding_span, &local_js),
          ImportOrExportKind::Value,
          &self.builder,
        ),
      };
      specifiers.push(specifier);
    }
    if !side_effect_only && specifiers.is_empty() {
      return None;
    }
    let declaration = ModuleDeclaration::new_import_declaration(
      span,
      if side_effect_only {
        None
      } else {
        Some(specifiers)
      },
      self.source_literal(source_span, source),
      None,
      None,
      ImportOrExportKind::Value,
      &self.builder,
    );
    Some(Statement::from(declaration))
  }

  /// Whether the local name `name` of this module carries a JavaScript
  /// value (see `lower_import`'s elision rule), for local `export { … }`.
  fn local_is_value(&self, db: &dyn Db, tree: &togi_hir::ModuleItemTree, name: &str) -> bool {
    for item in &tree.items {
      match item {
        Item::Struct(item) if item.name == name => return false,
        Item::Enum(item) if item.name == name => return false,
        Item::TypeAlias(item) if item.name == name => return false,
        // An effect's own name is a type (its interface in `.d.ts`);
        // an operation name carries no JavaScript value either (see
        // `export_is_operation`).
        Item::Effect(item)
          if item.name == name
            || item
              .operations
              .iter()
              .any(|operation| operation.name == name) =>
        {
          return false;
        },
        Item::Function(item) if item.name == name || item.js_name() == name => return true,
        Item::Import(item) =>
          for binding in &item.bindings {
            if binding.local == name {
              let Some(source) = &item.source else {
                return true;
              };
              return self
                .target_exports(db, source)
                .is_none_or(|exports| match binding.kind {
                  togi_hir::ImportBindingKind::Namespace => true,
                  togi_hir::ImportBindingKind::Default => exports.exports_value("default"),
                  togi_hir::ImportBindingKind::Named =>
                    exports.exports_value(&binding.imported)
                      && !self.export_is_operation(db, source, &binding.imported),
                });
            }
          },
        _ => {},
      }
    }
    true
  }

  /// `export { … }` (local) and `export { … } from '…'` (ADR-0018),
  /// dropping type-only specifiers and specifiers already exported by
  /// their declaration under the same name.
  fn lower_export_named(
    &self,
    db: &dyn Db,
    item: &togi_hir::ExportNamedItem,
    tree: &togi_hir::ModuleItemTree,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Option<Statement<'a>> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    let target_exports = item
      .source
      .as_deref()
      .and_then(|source| self.target_exports(db, source));
    let mut specifiers = ArenaVec::new_in(&self.builder);
    for (specifier, range) in item.specifiers.iter().zip(&item_map.specifiers) {
      let spec_span = span_of(*range);
      let local = if item.source.is_none() {
        if !self.local_is_value(db, tree, &specifier.name) {
          continue;
        }
        // `export fn foo` already exports `foo`; repeating it in
        // `export { foo }` would be a duplicate JS export.
        let already_exported = tree.items.iter().any(|decl| match decl {
          Item::Function(decl) =>
            decl.exported && decl.name == specifier.name && specifier.exported() == specifier.name,
          _ => false,
        });
        if already_exported {
          continue;
        }
        let js = self.lookup(&specifier.name);
        self.module_export_name(spec_span, &js)
      } else {
        if let Some(exports) = &target_exports
          && (!exports.exports_value(&specifier.name)
            || item
              .source
              .as_deref()
              .is_some_and(|source| self.export_is_operation(db, source, &specifier.name)))
        {
          continue;
        }
        self.module_export_name(spec_span, &specifier.name)
      };
      specifiers.push(ExportSpecifier::new(
        spec_span,
        local,
        self.module_export_name(spec_span, specifier.exported()),
        ImportOrExportKind::Value,
        &self.builder,
      ));
    }
    if specifiers.is_empty() {
      return None;
    }
    let declaration = match &item.source {
      Some(source) => {
        let source_span = item_map.source.map_or(span, span_of);
        ModuleDeclaration::new_export_from_declaration(
          span,
          specifiers,
          self.source_literal(source_span, source),
          ImportOrExportKind::Value,
          None,
          &self.builder,
        )
      },
      None => ModuleDeclaration::new_export_named_declaration(
        span,
        specifiers,
        ImportOrExportKind::Value,
        &self.builder,
      ),
    };
    Some(Statement::from(declaration))
  }

  /// `export * from '…'` / `export * as ns from '…'`: JavaScript repeats
  /// the re-export itself, so only the specifier is rewritten.
  fn lower_export_all(
    &self,
    item: &togi_hir::ExportAllItem,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Option<Statement<'a>> {
    let item_map = tree_map.item(item.id);
    let span = span_of(item_map.range);
    let source_span = item_map.source.map_or(span, span_of);
    let exported = item
      .name
      .as_deref()
      .map(|name| self.module_export_name(span, name));
    let declaration = ModuleDeclaration::new_export_all_declaration(
      span,
      exported,
      self.source_literal(source_span, item.source.as_ref()?),
      None,
      ImportOrExportKind::Value,
      &self.builder,
    );
    Some(Statement::from(declaration))
  }

  /// `export default expr`: flattening statements for a complex
  /// expression precede the export declaration.
  fn lower_export_default(
    &mut self,
    item: &togi_hir::ExportDefaultItem,
    body: &Body,
    map: &BodySourceMap,
    tree_map: &ModuleItemTreeSourceMap,
  ) -> Vec<Statement<'a>> {
    let Some(tail) = body.tail else {
      return Vec::new();
    };
    let span = span_of(tree_map.item(item.id).range);
    let mut sink = Vec::new();
    let expression = self.lower_expr(body, map, tail, &mut sink);
    sink.push(Statement::from(
      ModuleDeclaration::new_export_default_declaration(
        span,
        ExportDefaultDeclarationKind::from(expression),
        &self.builder,
      ),
    ));
    sink
  }

  /// Plans the `_tco` loop for one function (see the module docs):
  /// every parameter must be a plain identifier or wildcard, no
  /// parameter may be captured by a nested closure, the function's
  /// own name must not be rebound in the body, and at least one
  /// tail-position self-call with exactly matching positional arity
  /// must exist. The current scope must already own the parameters'
  /// bindings (for the call-site name checks).
  fn plan_tail_call(
    &self,
    ctx: &TcoCtx,
    body: &Body,
    params: &[Param],
    statements: &[HirStatement],
    tail: Option<ExprId>,
  ) -> Option<TcoCtx> {
    let simple_params = params.iter().all(|param| {
      param
        .pattern
        .is_none_or(|pattern| match body.pattern(pattern) {
          Pattern::Wildcard => true,
          Pattern::Bind { name, .. } | Pattern::Identifier { name, .. } => name == &param.name,
          _ => false,
        })
    });
    if !simple_params {
      return None;
    }
    let param_names: BTreeSet<String> = params.iter().map(|param| param.name.clone()).collect();
    if params_captured(body, statements, tail, &param_names) {
      return None;
    }
    if let Some(source) = &ctx.source_name {
      let shadowed = param_names.contains(source)
        || statements
          .iter()
          .any(|stmt| self.stmt_binds_name(body, stmt, source, 0))
        || tail.is_some_and(|tail| self.expr_binds_name(body, tail, source, 0));
      if shadowed {
        return None;
      }
    }
    let found = statements
      .iter()
      .any(|stmt| self.stmt_contains_tco_call(body, stmt, ctx, 0))
      || tail.is_some_and(|tail| self.expr_contains_tco_call(body, tail, ctx, true, false, 0))
      || (tail.is_none()
        && matches!(statements.last(), Some(HirStatement::Expr(last))
          if self.expr_contains_tco_call(body, *last, ctx, true, false, 0)));
    found.then(|| ctx.clone())
  }

  /// The argument values (in parameter order) of `id` when it is a
  /// self-call of the planned function with exactly matching,
  /// purely positional arity: a bare-name call for a plain/local
  /// `fn` (resolving to the function's own binding at this site),
  /// or a resolved method call to the same `Type$name` function for
  /// a method (the receiver, when written as a dot call, first).
  fn tco_call_values(&self, body: &Body, id: ExprId, ctx: &TcoCtx) -> Option<Vec<ExprId>> {
    let (callee, args) = match body.exprs.get(id.index()) {
      Some(Expr::Call { callee, args, .. }) => (*callee, args.clone()),
      _ => return None,
    };
    let mut written = Vec::with_capacity(args.len());
    for arg in &args {
      match arg {
        CallArg::Positional(value) => written.push(*value),
        CallArg::Spread(_) | CallArg::Named { .. } => return None,
      }
    }
    if self.intrinsic_calls.contains_key(&id.0) {
      return None;
    }
    if let Some(call) = self.method_calls.get(&id.0) {
      if call.js_name != ctx.js_name {
        return None;
      }
      if call.module != self.from_path {
        return None;
      }
      let mut values: Vec<ExprId> = call.receiver.into_iter().collect();
      values.extend(written);
      return (values.len() == ctx.param_js.len()).then_some(values);
    }
    let source = ctx.source_name.as_ref()?;
    let Some(Expr::Name(name)) = body.exprs.get(callee.index()) else {
      return None;
    };
    if name != source
      || self.lookup(name) != ctx.js_name
      || self.never_kind_of(callee).is_some()
      || self.ctor_of_expr(callee).is_some()
    {
      return None;
    }
    (written.len() == ctx.param_js.len()).then_some(written)
  }

  /// Whether `id` contains an eligible tail self-call: in tail
  /// position (`tail`) it is the call itself; a `return` makes its
  /// value tail wherever it stands. `blocked` (inside a `handle`
  /// expression or a `.try`) and nested closures end the search —
  /// a call there is never the function's own tail.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind, each recursing into sub-expressions"
  )]
  fn expr_contains_tco_call(
    &self,
    body: &Body,
    id: ExprId,
    ctx: &TcoCtx,
    tail: bool,
    blocked: bool,
    depth: usize,
  ) -> bool {
    if depth > 512 {
      return false;
    }
    let Some(expr) = body.exprs.get(id.index()) else {
      return false;
    };
    match expr {
      Expr::Call { callee, args, .. } => {
        let (callee, args) = (*callee, args.clone());
        (tail && !blocked && self.tco_call_values(body, id, ctx).is_some())
          || self.expr_contains_tco_call(body, callee, ctx, false, blocked, depth + 1)
          || args.iter().any(|arg| match arg {
            CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
              self.expr_contains_tco_call(body, *value, ctx, false, blocked, depth + 1),
          })
      },
      Expr::Return(value) => match value {
        Some(value) if !blocked =>
          self.expr_contains_tco_call(body, *value, ctx, true, false, depth + 1),
        Some(value) => self.expr_contains_tco_call(body, *value, ctx, false, true, depth + 1),
        None => false,
      },
      Expr::Block {
        statements,
        tail: block_tail,
      } =>
        statements
          .iter()
          .any(|stmt| self.stmt_contains_tco_call(body, stmt, ctx, depth + 1))
          || block_tail.is_some_and(|block_tail| {
            self.expr_contains_tco_call(body, block_tail, ctx, tail, blocked, depth + 1)
          }),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(condition) =>
            self.expr_contains_tco_call(body, *condition, ctx, false, blocked, depth + 1),
          IfCondition::Let { value, .. } =>
            self.expr_contains_tco_call(body, *value, ctx, false, blocked, depth + 1),
        };
        in_condition
          || self.expr_contains_tco_call(body, *then_branch, ctx, tail, blocked, depth + 1)
          || else_branch.is_some_and(|else_id| {
            self.expr_contains_tco_call(body, else_id, ctx, tail, blocked, depth + 1)
          })
      },
      Expr::Match { subject, arms } =>
        self.expr_contains_tco_call(body, *subject, ctx, false, blocked, depth + 1)
          || arms.iter().any(|arm| {
            arm.guard.is_some_and(|guard| {
              self.expr_contains_tco_call(body, guard, ctx, false, blocked, depth + 1)
            }) || self.expr_contains_tco_call(body, arm.body, ctx, tail, blocked, depth + 1)
          }),
      Expr::Unsafe(inner) =>
        self.expr_contains_tco_call(body, *inner, ctx, tail, blocked, depth + 1),
      Expr::Handle { expr, .. } =>
        self.expr_contains_tco_call(body, *expr, ctx, false, true, depth + 1),
      Expr::Try(arg) => self.expr_contains_tco_call(body, *arg, ctx, false, true, depth + 1),
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
        self.expr_contains_tco_call(body, *left, ctx, false, blocked, depth + 1)
          || self.expr_contains_tco_call(body, *right, ctx, false, blocked, depth + 1),
      Expr::Unary { arg, .. } | Expr::Propagate(arg) | Expr::Await(arg) | Expr::Spread(arg) =>
        self.expr_contains_tco_call(body, *arg, ctx, false, blocked, depth + 1),
      Expr::Array(elements) | Expr::Tuple(elements) => elements
        .iter()
        .any(|e| self.expr_contains_tco_call(body, *e, ctx, false, blocked, depth + 1)),
      Expr::Record { fields } => fields
        .iter()
        .any(|f| self.expr_contains_tco_call(body, f.value(), ctx, false, blocked, depth + 1)),
      Expr::Jsx {
        tag,
        attributes,
        children,
      } =>
        matches!(tag, JsxTag::Component(component) if self.expr_contains_tco_call(body, *component, ctx, false, blocked, depth + 1))
          || attributes
            .iter()
            .any(|a| self.expr_contains_tco_call(body, a.value(), ctx, false, blocked, depth + 1))
          || children
            .iter()
            .any(|e| self.expr_contains_tco_call(body, *e, ctx, false, blocked, depth + 1)),
      Expr::Template { exprs, .. } => exprs
        .iter()
        .any(|e| self.expr_contains_tco_call(body, *e, ctx, false, blocked, depth + 1)),
      Expr::Range { start, end, .. } =>
        self.expr_contains_tco_call(body, *start, ctx, false, blocked, depth + 1)
          || self.expr_contains_tco_call(body, *end, ctx, false, blocked, depth + 1),
      Expr::New { callee, args } =>
        self.expr_contains_tco_call(body, *callee, ctx, false, blocked, depth + 1)
          || args
            .iter()
            .any(|a| self.expr_contains_tco_call(body, *a, ctx, false, blocked, depth + 1)),
      Expr::Index { object, index } =>
        self.expr_contains_tco_call(body, *object, ctx, false, blocked, depth + 1)
          || self.expr_contains_tco_call(body, *index, ctx, false, blocked, depth + 1),
      Expr::Member { object, .. } =>
        self.expr_contains_tco_call(body, *object, ctx, false, blocked, depth + 1),
      Expr::Closure { .. }
      | Expr::Name(_)
      | Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. } => false,
    }
  }

  fn stmt_contains_tco_call(
    &self,
    body: &Body,
    stmt: &HirStatement,
    ctx: &TcoCtx,
    depth: usize,
  ) -> bool {
    if depth > 512 {
      return false;
    }
    match stmt {
      HirStatement::Return(value) => value
        .is_some_and(|value| self.expr_contains_tco_call(body, value, ctx, true, false, depth + 1)),
      HirStatement::Let {
        init, else_block, ..
      } =>
        self.expr_contains_tco_call(body, *init, ctx, false, false, depth + 1)
          || else_block.is_some_and(|else_id| {
            self.expr_contains_tco_call(body, else_id, ctx, false, false, depth + 1)
          }),
      HirStatement::Assign { target, value, .. } =>
        self.expr_contains_tco_call(body, *target, ctx, false, false, depth + 1)
          || self.expr_contains_tco_call(body, *value, ctx, false, false, depth + 1),
      HirStatement::Expr(expr) =>
        self.expr_contains_tco_call(body, *expr, ctx, false, false, depth + 1),
      HirStatement::For {
        iterable,
        body: loop_body,
        ..
      } => {
        let in_iterable = match iterable {
          ForIterable::Expr(iterable) =>
            self.expr_contains_tco_call(body, *iterable, ctx, false, false, depth + 1),
          ForIterable::Range { start, end, .. } =>
            self.expr_contains_tco_call(body, *start, ctx, false, false, depth + 1)
              || self.expr_contains_tco_call(body, *end, ctx, false, false, depth + 1),
        };
        in_iterable || self.expr_contains_tco_call(body, *loop_body, ctx, false, false, depth + 1)
      },
      HirStatement::While {
        condition,
        body: loop_body,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(condition) =>
            self.expr_contains_tco_call(body, *condition, ctx, false, false, depth + 1),
          IfCondition::Let { value, .. } =>
            self.expr_contains_tco_call(body, *value, ctx, false, false, depth + 1),
        };
        in_condition || self.expr_contains_tco_call(body, *loop_body, ctx, false, false, depth + 1)
      },
      HirStatement::LocalFn { .. }
      | HirStatement::Break
      | HirStatement::Continue
      | HirStatement::Unsupported { .. } => false,
    }
  }

  /// Emits a tail self-call (`id`, or the value of a `return id`) as
  /// simultaneous parameter assignment plus `continue _tco`: every
  /// argument is evaluated into a fresh temporary first, so a swap
  /// like `f(b, a + b)` reads the old parameters throughout. Returns
  /// whether `id` was such a call under an active plan.
  fn emit_tail_self_call(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> bool {
    let Some(ctx) = self.tco.clone() else {
      return false;
    };
    let call_id = match body.exprs.get(id.index()) {
      Some(Expr::Return(Some(inner))) => *inner,
      _ => id,
    };
    let Some(values) = self.tco_call_values(body, call_id, &ctx) else {
      return false;
    };
    let span = span_of(map.expr_range(call_id));
    let mut temps = Vec::with_capacity(values.len());
    for value in values {
      let temp = self.fresh_temp();
      sink.push(self.declare_temp(span, &temp));
      self.assign_expr_to(value, &temp, body, map, sink);
      temps.push(temp);
    }
    for (param, temp) in ctx.param_js.iter().zip(&temps) {
      sink.push(self.assign_to(span, param, self.ident_expr(span, temp)));
    }
    sink.push(Statement::new_continue_statement(
      span,
      Some(LabelIdentifier::new(
        span,
        self.ident("_tco"),
        &self.builder,
      )),
      &self.builder,
    ));
    true
  }

  /// Wraps a planned function's statements in its `_tco: while
  /// (true)` loop. The trailing bare `return` is the implicit
  /// fallthrough (a body that can reach its end without returning)
  /// and is unreachable on every path that returns or tail-calls.
  /// The label keeps user `break`/`continue` aimed at their own
  /// inner loops.
  fn wrap_tco_loop(&self, span: Span, mut statements: Vec<Statement<'a>>) -> Statement<'a> {
    statements.push(Statement::new_return_statement(span, None, &self.builder));
    let loop_stmt = Statement::new_while_statement(
      span,
      Expression::new_boolean_literal(span, true, &self.builder),
      self.block_statement(span, statements),
      &self.builder,
    );
    Statement::new_labeled_statement(
      span,
      LabelIdentifier::new(span, self.ident("_tco"), &self.builder),
      loop_stmt,
      &self.builder,
    )
  }

  /// Function-body contents: statements, then the tail as `return`.
  /// The current scope must already own the parameters' bindings.
  fn emit_body_contents(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    statements: &[HirStatement],
    tail: Option<ExprId>,
    skip_statements: &BTreeSet<usize>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    self.pre_bind_local_fns(statements);
    for (index, stmt) in statements.iter().enumerate() {
      // A synthetic pattern-parameter `let` whose parameter became a
      // JavaScript destructuring parameter (see
      // `bind_and_formal_params`) has nothing left to do.
      if skip_statements.contains(&index) {
        continue;
      }
      // With no tail expression, a self-call as the very last
      // statement is in tail position (nothing runs after it): it
      // may restart the loop. Any earlier statement — and any
      // statement inside a loop — is not a tail call.
      if tail.is_none()
        && index + 1 == statements.len()
        && let HirStatement::Expr(expr) = stmt
        && self.emit_tail_self_call(*expr, body, map, sink)
      {
        continue;
      }
      self.lower_statement_into(body, map, stmt, sink);
    }
    if let Some(tail) = tail {
      // The tail is in return position: a flattening tail (`match`,
      // a nested block/`if`, …) returns from each branch instead of
      // assigning a temporary that is then returned.
      self.emit_value_to(tail, ValueTarget::Return, body, map, sink);
    }
  }

  /// A block expression's contents in the current scope (the caller
  /// pushes/pops the scope owning this block). The tail goes to
  /// `target`: assigned to that already-declared name, returned, or
  /// emitted as an expression statement.
  fn emit_block_contents(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    block_id: ExprId,
    sink: &mut Vec<Statement<'a>>,
    target: ValueTarget,
  ) {
    let Expr::Block { statements, tail } = body.expr(block_id).clone() else {
      return;
    };
    self.pre_bind_local_fns(&statements);
    for stmt in &statements {
      self.lower_statement_into(body, map, stmt, sink);
    }
    if let Some(tail) = tail {
      // Assigning through `assign_expr_to` lets a flattening tail
      // (`.try`, `match`, a nested block, …) write the target
      // directly instead of chaining through its own temporary.
      self.emit_value_to(tail, target, body, map, sink);
    }
  }

  /// Emits `id` for `target`: a `Never` expression is its own
  /// statement; a flattening expression (`match`, a non-ternary `if`,
  /// a block, `unsafe`) writes the target directly; anything else is
  /// lowered to a value and assigned, returned, or stated as the
  /// target calls for.
  fn emit_value_to(
    &mut self,
    id: ExprId,
    target: ValueTarget,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match target {
      ValueTarget::Assign(target) => self.assign_expr_to(id, &target, body, map, sink),
      ValueTarget::Discard => self.lower_expr_statement_into(id, body, map, sink),
      ValueTarget::Return => {
        if self.emit_tail_self_call(id, body, map, sink) {
          return;
        }
        if self.is_never_statement_expr(body, id) {
          self.lower_expr_statement_into(id, body, map, sink);
          return;
        }
        let span = span_of(map.expr_range(id));
        match body.expr(id).clone() {
          Expr::Match { subject, arms } => {
            self.lower_match_into(
              MatchParts {
                id,
                subject,
                arms: &arms,
                target: ValueTarget::Return,
                span,
              },
              body,
              map,
              sink,
            );
          },
          // Under a tail-call plan a tail `if` always flattens, so a
          // branch self-call can become `continue _tco` instead of a
          // nested call inside a conditional expression.
          Expr::If { .. } if self.ternary_parts(body, id).is_none() || self.tco.is_some() => {
            let Expr::If {
              condition,
              then_branch,
              else_branch,
            } = body.expr(id).clone()
            else {
              unreachable!("checked by the match guard");
            };
            self.lower_if_to_target(
              IfParts {
                condition,
                then_branch,
                else_branch,
                span,
              },
              &ValueTarget::Return,
              body,
              map,
              sink,
            );
          },
          Expr::Unsafe(block) => {
            self.push_inline_scope();
            self.emit_block_contents(body, map, block, sink, ValueTarget::Return);
            self.pop_scope();
          },
          Expr::Block { .. } => {
            self.push_inline_scope();
            self.emit_block_contents(body, map, id, sink, ValueTarget::Return);
            self.pop_scope();
          },
          Expr::Handle { expr, clauses } => {
            self.lower_handle_to(
              HandleParts {
                id,
                expr,
                clauses: &clauses,
                target: &ValueTarget::Return,
              },
              body,
              map,
              sink,
            );
          },
          _ => {
            let value = self.lower_expr(body, map, id, sink);
            self.emit_return_into(span, Some(value), body, map, sink);
          },
        }
      },
    }
  }

  /// Evaluates `id` and assigns the result to the already-declared
  /// JavaScript variable `target`, flattening conditionals into `sink`.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per flattening expression kind, mirroring emit_value_to"
  )]
  fn assign_expr_to(
    &mut self,
    id: ExprId,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    // A `panic`/`unreachable` call, or a `return`/`break`/`continue`
    // expression, assigns nothing: its statement is the whole effect.
    if self.emit_throw_for_never(body, map, id, sink) {
      return;
    }
    if self.is_never_statement_expr(body, id) {
      self.lower_expr(body, map, id, sink);
      return;
    }
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } if self.ternary_parts(body, id).is_none() => {
        self.lower_if_to_target(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          &ValueTarget::assign(target),
          body,
          map,
          sink,
        );
      },
      Expr::Match { subject, arms } => {
        self.lower_match_into(
          MatchParts {
            id,
            subject,
            arms: &arms,
            target: ValueTarget::assign(target),
            span,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Unsafe(block) => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, block, sink, ValueTarget::assign(target));
        self.pop_scope();
      },
      Expr::Block { .. } => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, id, sink, ValueTarget::assign(target));
        self.pop_scope();
      },
      Expr::Handle { expr, clauses } => {
        let target = ValueTarget::assign(target);
        self.lower_handle_to(
          HandleParts {
            id,
            expr,
            clauses: &clauses,
            target: &target,
          },
          body,
          map,
          sink,
        );
      },
      // `.try` and `?` write their result straight to `target` (the
      // caller declared it), instead of producing their own temporary
      // and chaining `target = _t` after it.
      Expr::Try(argument) => {
        self.lower_try_to(argument, span, target, body, map, sink);
      },
      Expr::Propagate(argument) => {
        self.lower_propagate_to(
          PropagateParts {
            id,
            argument,
            target,
            span,
          },
          body,
          map,
          sink,
        );
      },
      // An intrinsic method call likewise writes straight to
      // `target` instead of through its own result temporary.
      Expr::Call { callee, args, .. } if self.intrinsic_calls.contains_key(&id.0) => {
        if let Some(Expr::Member { object, name }) = body.exprs.get(callee.index()).cloned() {
          self.lower_intrinsic_to(
            IntrinsicParts {
              id,
              object,
              name: &name,
              args: &args,
              span,
            },
            target,
            body,
            map,
            sink,
          );
        }
      },
      // Simple expressions — and ternary-eligible `if`s, which
      // `lower_expr` renders as a conditional expression.
      _ => {
        let value = self.lower_expr(body, map, id, sink);
        sink.push(self.assign_to(span, target, value));
      },
    }
  }

  fn lower_statement_into(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    stmt: &HirStatement,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match stmt {
      HirStatement::LocalFn { name, definition } => {
        let (name, definition) = (name.clone(), *definition);
        self.emit_local_fn(&name, definition, body, map, sink);
      },
      HirStatement::Let {
        pattern,
        init,
        else_block,
        ..
      } => {
        let (pattern, init, else_block) = (*pattern, *init, *else_block);
        self.lower_let_into(pattern, init, else_block, body, map, sink);
      },
      HirStatement::Assign {
        target,
        operator,
        value,
      } => {
        let (target, operator, value) = (*target, *operator, *value);
        let span = span_of(map.expr_range(target));
        let lowered_target = self.lower_expr(body, map, target, sink);
        let target = self.assignment_target(span, lowered_target);
        let value = self.lower_expr(body, map, value, sink);
        sink.push(self.expr_statement(
          span,
          Expression::new_assignment_expression(
            span,
            assignment_operator(operator),
            target,
            value,
            &self.builder,
          ),
        ));
      },
      HirStatement::Expr(expr) => {
        let expr = *expr;
        self.lower_expr_statement_into(expr, body, map, sink);
      },
      HirStatement::Return(value) => {
        // Under a tail-call plan a returned flattening expression
        // goes through return position like a tail expression, so a
        // returned self-call becomes `continue _tco`.
        if self.tco.is_some()
          && let Some(value) = value
          && matches!(
            body.expr(*value),
            Expr::Call { .. }
              | Expr::Return(_)
              | Expr::If { .. }
              | Expr::Match { .. }
              | Expr::Block { .. }
              | Expr::Unsafe(_)
          )
        {
          self.emit_value_to(*value, ValueTarget::Return, body, map, sink);
        } else {
          let argument = value.map(|value| self.lower_expr(body, map, value, sink));
          self.emit_return_into(SPAN, argument, body, map, sink);
        }
      },
      HirStatement::Break => {
        sink.push(Statement::new_break_statement(SPAN, None, &self.builder));
      },
      HirStatement::Continue => {
        sink.push(Statement::new_continue_statement(SPAN, None, &self.builder));
      },
      HirStatement::For {
        pattern,
        iterable,
        body: loop_body,
      } => {
        let (pattern, iterable, loop_body) = (*pattern, iterable.clone(), *loop_body);
        self.lower_for_into(pattern, &iterable, loop_body, body, map, sink);
      },
      HirStatement::While {
        condition,
        body: loop_body,
      } => {
        let (condition, loop_body) = (*condition, *loop_body);
        self.lower_while_into(condition, loop_body, body, map, sink);
      },
      // Unreachable when emission runs (a diagnostic exists); an empty
      // statement keeps totality without inventing semantics.
      HirStatement::Unsupported { .. } => {
        sink.push(Statement::new_empty_statement(SPAN, &self.builder));
      },
    }
  }

  fn lower_expr_statement_into(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    if self.emit_throw_for_never(body, map, id, sink) {
      return;
    }
    // A discarded expression statement is never a tail call: code
    // after it (or the enclosing loop) must still run. Tail self-calls
    // are rewritten only from return position (`ValueTarget::Return`)
    // and from a function body's final statement (see
    // `emit_body_contents`).
    if self.is_never_statement_expr(body, id) {
      // `lower_expr` emits the `return`/`break`/`continue` statement (and
      // returns a placeholder value that must not become a statement).
      self.lower_expr(body, map, id, sink);
      return;
    }
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        self.lower_if_statement(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Match { subject, arms } => {
        self.lower_match_into(
          MatchParts {
            id,
            subject,
            arms: &arms,
            target: ValueTarget::Discard,
            span,
          },
          body,
          map,
          sink,
        );
      },
      Expr::Unsafe(block) => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, block, sink, ValueTarget::Discard);
        self.pop_scope();
      },
      Expr::Block { .. } => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, id, sink, ValueTarget::Discard);
        self.pop_scope();
      },
      Expr::Handle { expr, clauses } => {
        self.lower_handle_to(
          HandleParts {
            id,
            expr,
            clauses: &clauses,
            target: &ValueTarget::Discard,
          },
          body,
          map,
          sink,
        );
      },
      // As statements, `.try`/`?` need no result expression statement
      // after their own statements (`_t;` would say nothing).
      Expr::Try(argument) => {
        self.lower_try(argument, span, body, map, sink);
      },
      Expr::Propagate(argument) => {
        self.lower_propagate(id, argument, span, body, map, sink);
      },
      // As a statement, an intrinsic call needs no result
      // expression statement after its own statements either.
      Expr::Call { callee, args, .. } if self.intrinsic_calls.contains_key(&id.0) => {
        if let Some(Expr::Member { object, name }) = body.exprs.get(callee.index()).cloned() {
          let _ = self.lower_intrinsic(
            IntrinsicParts {
              id,
              object,
              name: &name,
              args: &args,
              span,
            },
            body,
            map,
            sink,
          );
        }
      },
      _ => {
        let value = self.lower_expr(body, map, id, sink);
        sink.push(self.expr_statement(span, value));
      },
    }
  }

  /// Whether `let <name> = <init>` may assign `name` directly (see
  /// the `Bind` arm of `lower_let_into`): the initializer reaches a
  /// `match` (through blocks/`unsafe`), `name` would bind without
  /// renaming, and nothing inside the initializer binds `name` in a
  /// scope flattened into the enclosing JavaScript block.
  fn direct_match_let_target(&self, body: &Body, init: ExprId, name: &str) -> bool {
    fn reaches_match(body: &Body, id: ExprId, depth: usize) -> bool {
      if depth > 512 {
        return false;
      }
      match body.exprs.get(id.index()) {
        Some(Expr::Match { .. }) => true,
        Some(Expr::Block { tail, .. }) =>
          tail.is_some_and(|tail| reaches_match(body, tail, depth + 1)),
        Some(Expr::Unsafe(inner)) => reaches_match(body, *inner, depth + 1),
        _ => false,
      }
    }
    if !reaches_match(body, init, 0) {
      return false;
    }
    let shadowed = self
      .scopes
      .iter()
      .rev()
      .skip(1)
      .any(|scope| scope.map.get(name).is_some_and(|js| js == name));
    // Scope-chain walk mirroring `bind_here_inner` (which is also what
    // `bind_let_here` adds the shadow check to): stop at the js_block.
    let mut taken_names: BTreeSet<String> = BTreeSet::new();
    for scope in self.scopes.iter().rev() {
      taken_names.extend(scope.js_names.iter().cloned());
      if scope.js_block {
        break;
      }
    }
    !taken_names.contains(name) && !shadowed && !self.expr_binds_name(body, init, name, 0)
  }

  /// Whether `pattern` binds `name`.
  fn pattern_binds_name(&self, body: &Body, pattern: PatternId, name: &str) -> bool {
    let classified: BTreeMap<PatternId, ResolvedPattern> = self
      .pattern_resolved
      .iter()
      .map(|(index, resolved)| (PatternId(*index), resolved.clone()))
      .collect();
    let mut binds = Vec::new();
    pattern_binds(body, pattern, &classified, &mut binds, 0);
    binds.iter().any(|(bound, _)| bound == name)
  }

  /// Whether lowering `id` binds `name` anywhere nested (pattern or
  /// `let` bindings, closure parameters, local `fn`s) — a
  /// conservative scan for `direct_match_let_target`.
  fn expr_binds_name(&self, body: &Body, id: ExprId, name: &str, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match body.exprs.get(id.index()) {
      Some(Expr::Block { statements, tail }) =>
        statements
          .iter()
          .any(|stmt| self.stmt_binds_name(body, stmt, name, depth + 1))
          || tail.is_some_and(|tail| self.expr_binds_name(body, tail, name, depth + 1)),
      Some(Expr::If {
        condition,
        then_branch,
        else_branch,
      }) => {
        let in_condition = match condition {
          IfCondition::Expr(condition) => self.expr_binds_name(body, *condition, name, depth + 1),
          IfCondition::Let { pattern, value } =>
            self.pattern_binds_name(body, *pattern, name)
              || self.expr_binds_name(body, *value, name, depth + 1),
        };
        in_condition
          || self.expr_binds_name(body, *then_branch, name, depth + 1)
          || else_branch.is_some_and(|else_id| self.expr_binds_name(body, else_id, name, depth + 1))
      },
      Some(Expr::Match { subject, arms }) =>
        self.expr_binds_name(body, *subject, name, depth + 1)
          || arms.iter().any(|arm| {
            self.pattern_binds_name(body, arm.pattern, name)
              || arm
                .guard
                .is_some_and(|guard| self.expr_binds_name(body, guard, name, depth + 1))
              || self.expr_binds_name(body, arm.body, name, depth + 1)
          }),
      Some(Expr::Closure {
        params,
        body: inner,
        ..
      }) =>
        params.iter().any(|param| {
          param.name == name
            || param
              .pattern
              .is_some_and(|pattern| self.pattern_binds_name(body, pattern, name))
        }) || self.expr_binds_name(body, *inner, name, depth + 1),
      Some(Expr::Unsafe(inner)) => self.expr_binds_name(body, *inner, name, depth + 1),
      Some(Expr::Binary { left, right, .. } | Expr::Pipe { left, right }) =>
        self.expr_binds_name(body, *left, name, depth + 1)
          || self.expr_binds_name(body, *right, name, depth + 1),
      Some(
        Expr::Unary { arg, .. }
        | Expr::Try(arg)
        | Expr::Propagate(arg)
        | Expr::Await(arg)
        | Expr::Spread(arg),
      ) => self.expr_binds_name(body, *arg, name, depth + 1),
      Some(Expr::Return(value)) =>
        value.is_some_and(|value| self.expr_binds_name(body, value, name, depth + 1)),
      Some(Expr::Array(elements) | Expr::Tuple(elements)) => elements
        .iter()
        .any(|e| self.expr_binds_name(body, *e, name, depth + 1)),
      Some(Expr::Record { fields }) => fields
        .iter()
        .any(|f| self.expr_binds_name(body, f.value(), name, depth + 1)),
      Some(Expr::Jsx {
        tag,
        attributes,
        children,
      }) =>
        matches!(tag, JsxTag::Component(component) if self.expr_binds_name(body, *component, name, depth + 1))
          || attributes
            .iter()
            .any(|a| self.expr_binds_name(body, a.value(), name, depth + 1))
          || children
            .iter()
            .any(|e| self.expr_binds_name(body, *e, name, depth + 1)),
      Some(Expr::Template { exprs, .. }) => exprs
        .iter()
        .any(|e| self.expr_binds_name(body, *e, name, depth + 1)),
      Some(Expr::Range { start, end, .. }) =>
        self.expr_binds_name(body, *start, name, depth + 1)
          || self.expr_binds_name(body, *end, name, depth + 1),
      Some(Expr::New { callee, args }) =>
        self.expr_binds_name(body, *callee, name, depth + 1)
          || args
            .iter()
            .any(|a| self.expr_binds_name(body, *a, name, depth + 1)),
      Some(Expr::Call { callee, args, .. }) =>
        self.expr_binds_name(body, *callee, name, depth + 1)
          || args.iter().any(|arg| match arg {
            CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
              self.expr_binds_name(body, *value, name, depth + 1),
          }),
      Some(Expr::Index { object, index }) =>
        self.expr_binds_name(body, *object, name, depth + 1)
          || self.expr_binds_name(body, *index, name, depth + 1),
      Some(Expr::Member { object, .. }) => self.expr_binds_name(body, *object, name, depth + 1),
      _ => false,
    }
  }

  fn stmt_binds_name(&self, body: &Body, stmt: &HirStatement, name: &str, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match stmt {
      HirStatement::Let {
        pattern,
        init,
        else_block,
        ..
      } =>
        self.pattern_binds_name(body, *pattern, name)
          || self.expr_binds_name(body, *init, name, depth + 1)
          || else_block.is_some_and(|id| self.expr_binds_name(body, id, name, depth + 1)),
      HirStatement::Assign { target, value, .. } =>
        self.expr_binds_name(body, *target, name, depth + 1)
          || self.expr_binds_name(body, *value, name, depth + 1),
      HirStatement::Expr(expr) => self.expr_binds_name(body, *expr, name, depth + 1),
      HirStatement::Return(value) =>
        value.is_some_and(|value| self.expr_binds_name(body, value, name, depth + 1)),
      HirStatement::For {
        pattern,
        iterable,
        body: loop_body,
      } => {
        let in_iterable = match iterable {
          ForIterable::Expr(iterable) => self.expr_binds_name(body, *iterable, name, depth + 1),
          ForIterable::Range { start, end, .. } =>
            self.expr_binds_name(body, *start, name, depth + 1)
              || self.expr_binds_name(body, *end, name, depth + 1),
        };
        self.pattern_binds_name(body, *pattern, name)
          || in_iterable
          || self.expr_binds_name(body, *loop_body, name, depth + 1)
      },
      HirStatement::While {
        condition,
        body: loop_body,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(condition) => self.expr_binds_name(body, *condition, name, depth + 1),
          IfCondition::Let { pattern, value } =>
            self.pattern_binds_name(body, *pattern, name)
              || self.expr_binds_name(body, *value, name, depth + 1),
        };
        in_condition || self.expr_binds_name(body, *loop_body, name, depth + 1)
      },
      HirStatement::LocalFn {
        name: fn_name,
        definition,
      } => fn_name == name || self.expr_binds_name(body, *definition, name, depth + 1),
      HirStatement::Break | HirStatement::Continue | HirStatement::Unsupported { .. } => false,
    }
  }

  fn lower_let_into(
    &mut self,
    pattern: PatternId,
    init: ExprId,
    else_block: Option<ExprId>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let pattern_span = span_of(map.pattern_range(pattern));
    let init_span = span_of(map.expr_range(init));
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if name != "_" && !self.pattern_is_ctor(pattern) =>
      {
        let kind = if mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        if self.is_pure(body, init, 0) {
          let value = self.lower_expr(body, map, init, sink);
          let js = self.bind_let_here(&name);
          sink.push(self.variable_statement(pattern_span, kind, &js, Some(value)));
        } else if self.direct_match_let_target(body, init, &name) {
          // `let x = match …`: declare `x` up front and let each arm
          // assign it directly (`let x; if … x = …`), instead of a
          // temporary copied afterwards. The binding enters the
          // scope only after the initializer lowered (its references
          // to an outer `x` stay outer); the eligibility check
          // guarantees the provisional name is the final one, and the
          // copy below repairs the exotic case it missed.
          sink.push(self.declare_temp(init_span, &name));
          self.assign_expr_to(init, &name, body, map, sink);
          let js = self.bind_let_here(&name);
          if js != name {
            sink.push(self.variable_statement(
              pattern_span,
              kind,
              &js,
              Some(self.ident_expr(init_span, &name)),
            ));
          }
        } else {
          let temp = self.fresh_temp();
          sink.push(self.declare_temp(init_span, &temp));
          self.assign_expr_to(init, &temp, body, map, sink);
          let js = self.bind_let_here(&name);
          sink.push(self.variable_statement(
            pattern_span,
            kind,
            &js,
            Some(self.ident_expr(init_span, &temp)),
          ));
        }
      },
      Pattern::Bind { .. } | Pattern::Identifier { .. } | Pattern::Wildcard => {
        // `let _ = expr` binds nothing: keep the evaluation, drop the
        // binding. (An `else` here is dead: `_` always matches.)
        let value = self.lower_expr(body, map, init, sink);
        sink.push(self.expr_statement(init_span, value));
      },
      _ => {
        // Composite or literal pattern: evaluate the initializer once
        // into a subject temporary — or read a plain local in place
        // (`let { name } = user`, and pattern-parameter prologues
        // reading `$param0` directly, with no copy) — optionally guard
        // with the `else` block, then extract each binding.
        let subject = if self.is_simple_name(body, init)
          && let Some(Expr::Name(init_name)) = body.exprs.get(init.index())
        {
          self.lookup(init_name)
        } else {
          let subject = self.fresh_temp();
          if self.is_pure(body, init, 0) {
            let value = self.lower_expr(body, map, init, sink);
            sink.push(self.variable_statement(
              init_span,
              VariableDeclarationKind::Const,
              &subject,
              Some(value),
            ));
          } else {
            sink.push(self.declare_temp(init_span, &subject));
            self.assign_expr_to(init, &subject, body, map, sink);
          }
          subject
        };
        let saved_decode_temps = std::mem::take(&mut self.decode_temps);
        {
          let mut path = Vec::new();
          self.declare_decode_temps(body, map, pattern, &subject, &mut path, sink);
        }
        if let Some(else_id) = else_block
          && let Some(test) = self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0)
        {
          let negated = Expression::new_unary_expression(
            pattern_span,
            UnaryOperator::LogicalNot,
            test,
            &self.builder,
          );
          let mut else_sink = Vec::new();
          self.push_scope();
          self.emit_block_contents(body, map, else_id, &mut else_sink, ValueTarget::Discard);
          self.pop_scope();
          sink.push(Statement::new_if_statement(
            pattern_span,
            negated,
            self.block_statement(pattern_span, else_sink),
            None,
            &self.builder,
          ));
        }
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, sink);
        self.decode_temps = saved_decode_temps;
      },
    }
  }

  /// Whether `root` (a loop body) assigns to `name` anywhere nested.
  fn body_assigns_to(body: &Body, root: ExprId, name: &str, depth: usize) -> bool {
    assigns_in_expr(body, root, name, depth)
  }

  fn lower_for_plain_into(
    &mut self,
    pattern: PatternId,
    iterable_expr: ExprId,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let pattern_span = span_of(map.pattern_range(pattern));
    let (name, mutable) = match body.pattern(pattern) {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable } =>
        (name.clone(), *mutable),
      _ => (String::new(), false),
    };
    let right = self.lower_expr(body, map, iterable_expr, sink);
    let mut body_sink = Vec::new();
    self.push_scope();
    let js = self.bind_here(&name);
    self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
    self.pop_scope();
    let kind = if mutable {
      VariableDeclarationKind::Let
    } else {
      VariableDeclarationKind::Const
    };
    let left = ForStatementLeft::VariableDeclaration(self.variable_declaration_boxed(
      pattern_span,
      kind,
      &js,
      None,
    ));
    sink.push(Statement::new_for_of_statement(
      pattern_span,
      false,
      left,
      right,
      self.block_statement(pattern_span, body_sink),
      &self.builder,
    ));
  }

  fn lower_for_into(
    &mut self,
    pattern: PatternId,
    iterable: &ForIterable,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let pattern_span = span_of(map.pattern_range(pattern));
    // Readability (review of 03): a plain binding the body never
    // assigns to iterates directly (`for (const x of xs)`); the hidden
    // temporary is only for destructuring / assigning bodies.
    let plain_bind = match body.pattern(pattern) {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if name != "_" && !self.pattern_is_ctor(pattern) =>
        Some((name.clone(), *mutable)),
      _ => None,
    };
    if let Some((name, _mutable)) = plain_bind
      && !Self::body_assigns_to(body, loop_body, &name, 0)
      && let ForIterable::Expr(iterable_expr) = iterable
    {
      self.lower_for_plain_into(pattern, *iterable_expr, loop_body, body, map, sink);
      return;
    }
    let loop_var = self.fresh_temp();
    // The iterable and bounds evaluate outside the loop variable's scope.
    let right = match iterable {
      ForIterable::Expr(iterable) => Some(self.lower_expr(body, map, *iterable, sink)),
      ForIterable::Range { .. } => None,
    };
    let range_parts = match iterable {
      ForIterable::Range {
        start,
        end,
        inclusive,
      } => {
        let start_expr = self.lower_expr(body, map, *start, sink);
        // The end bound is evaluated once, before the loop.
        let end_temp = self.fresh_temp();
        let end_span = span_of(map.expr_range(*end));
        let end_expr = self.lower_expr(body, map, *end, sink);
        sink.push(self.variable_statement(
          end_span,
          VariableDeclarationKind::Const,
          &end_temp,
          Some(end_expr),
        ));
        Some((start_expr, end_temp, *inclusive))
      },
      ForIterable::Expr(_) => None,
    };
    let mut body_sink = Vec::new();
    self.push_scope();
    let saved_decode_temps = std::mem::take(&mut self.decode_temps);
    {
      let mut path = Vec::new();
      self.declare_decode_temps(body, map, pattern, &loop_var, &mut path, &mut body_sink);
    }
    let mut path = Vec::new();
    self.emit_pattern_bindings(body, map, pattern, &loop_var, &mut path, &mut body_sink);
    self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
    self.decode_temps = saved_decode_temps;
    self.pop_scope();
    let js_body = self.block_statement(pattern_span, body_sink);
    match iterable {
      ForIterable::Expr(_) => {
        let right = right.expect("iterable lowered above");
        let left = ForStatementLeft::VariableDeclaration(self.variable_declaration_boxed(
          pattern_span,
          VariableDeclarationKind::Const,
          &loop_var,
          None,
        ));
        sink.push(Statement::new_for_of_statement(
          pattern_span,
          false,
          left,
          right,
          js_body,
          &self.builder,
        ));
      },
      ForIterable::Range { .. } => {
        let parts = range_parts.expect("bounds lowered above");
        self.lower_for_range(pattern_span, &loop_var, parts, js_body, sink);
      },
    }
  }

  fn lower_for_range(
    &self,
    span: Span,
    loop_var: &str,
    parts: (Expression<'a>, String, bool),
    js_body: Statement<'a>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let (start_expr, end_temp, inclusive) = parts;
    let init = ForStatementInit::VariableDeclaration(self.variable_declaration_boxed(
      span,
      VariableDeclarationKind::Let,
      loop_var,
      Some(start_expr),
    ));
    let test = Expression::new_binary_expression(
      span,
      self.ident_expr(span, loop_var),
      if inclusive {
        BinaryOperator::LessEqualThan
      } else {
        BinaryOperator::LessThan
      },
      self.ident_expr(span, &end_temp),
      &self.builder,
    );
    let update_target = SimpleAssignmentTarget::AssignmentTargetIdentifier(
      IdentifierReference::boxed(span, self.ident(loop_var), &self.builder),
    );
    let update = Expression::new_update_expression(
      span,
      UpdateOperator::Increment,
      false,
      update_target,
      &self.builder,
    );
    sink.push(Statement::new_for_statement(
      span,
      Some(init),
      Some(test),
      Some(update),
      js_body,
      &self.builder,
    ));
  }

  fn variable_declaration_boxed(
    &self,
    span: Span,
    kind: VariableDeclarationKind,
    js_name: &str,
    init: Option<Expression<'a>>,
  ) -> oxc_allocator::ArenaBox<'a, oxc_ast::ast::VariableDeclaration<'a>> {
    let binding = BindingPattern::new_binding_identifier(span, self.ident(js_name), &self.builder);
    let mut declarations = ArenaVec::new_in(&self.builder);
    declarations.push(oxc_ast::ast::VariableDeclarator::new(
      span,
      binding,
      None,
      init,
      false,
      &self.builder,
    ));
    oxc_ast::ast::VariableDeclaration::boxed(span, kind, declarations, false, &self.builder)
  }

  fn lower_while_into(
    &mut self,
    condition: IfCondition,
    loop_body: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = match condition {
      IfCondition::Expr(id) => span_of(map.expr_range(id)),
      IfCondition::Let { pattern, .. } => span_of(map.pattern_range(pattern)),
    };
    let mut body_sink = Vec::new();
    match condition {
      IfCondition::Expr(condition) => {
        let test = self.lower_expr(body, map, condition, sink);
        self.push_scope();
        self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
        self.pop_scope();
        sink.push(Statement::new_while_statement(
          span,
          test,
          self.block_statement(span, body_sink),
          &self.builder,
        ));
      },
      IfCondition::Let { pattern, value } => {
        // The subject is (re-)evaluated every iteration into a temp
        // declared before the loop; pattern bindings are extracted at
        // the top of each iteration's block.
        let subject = self.fresh_temp();
        sink.push(self.declare_temp(span, &subject));
        let value_expr = self.lower_expr(body, map, value, sink);
        let assign = Expression::new_assignment_expression(
          span,
          AssignmentOperator::Assign,
          AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
            IdentifierReference::boxed(span, self.ident(&subject), &self.builder),
          )),
          value_expr,
          &self.builder,
        );
        let test = match self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0) {
          Some(test) => Expression::new_logical_expression(
            span,
            assign,
            LogicalOperator::And,
            test,
            &self.builder,
          ),
          None => assign,
        };
        self.push_scope();
        // The test above cannot read a decode temporary (the
        // subject is re-evaluated each iteration), but the body's
        // bindings decode once per iteration here.
        let saved_decode_temps = std::mem::take(&mut self.decode_temps);
        {
          let mut path = Vec::new();
          self.declare_decode_temps(body, map, pattern, &subject, &mut path, &mut body_sink);
        }
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, &mut body_sink);
        self.emit_block_contents(body, map, loop_body, &mut body_sink, ValueTarget::Discard);
        self.decode_temps = saved_decode_temps;
        self.pop_scope();
        sink.push(Statement::new_while_statement(
          span,
          test,
          self.block_statement(span, body_sink),
          &self.builder,
        ));
      },
    }
  }

  /// An `if` in statement position.
  fn lower_if_statement(
    &mut self,
    parts: IfParts,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let IfParts {
      condition,
      then_branch,
      else_branch,
      span,
    } = parts;
    match condition {
      IfCondition::Expr(condition) => {
        let test = self.lower_expr(body, map, condition, sink);
        // Bindings from the branch are emitted in the scope pushed here,
        // which is exactly the JS block's scope.
        let mut then_sink = Vec::new();
        self.push_scope();
        self.emit_block_contents(body, map, then_branch, &mut then_sink, ValueTarget::Discard);
        self.pop_scope();
        let alternate = else_branch.map(|else_id| {
          let mut else_sink = Vec::new();
          self.emit_branch_statement(else_id, body, map, &mut else_sink);
          self.else_statement(span, else_sink)
        });
        sink.push(Statement::new_if_statement(
          span,
          test,
          self.block_statement(span, then_sink),
          alternate,
          &self.builder,
        ));
      },
      IfCondition::Let { pattern, value } => {
        let subject = self.fresh_temp();
        let value_expr = self.lower_expr(body, map, value, sink);
        sink.push(self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &subject,
          Some(value_expr),
        ));
        let saved_decode_temps = std::mem::take(&mut self.decode_temps);
        {
          let mut path = Vec::new();
          self.declare_decode_temps(body, map, pattern, &subject, &mut path, sink);
        }
        let test = self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0);
        let mut then_sink = Vec::new();
        self.push_scope();
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, &mut then_sink);
        self.emit_block_contents(body, map, then_branch, &mut then_sink, ValueTarget::Discard);
        self.pop_scope();
        match test {
          Some(test) => {
            let alternate = else_branch.map(|else_id| {
              let mut else_sink = Vec::new();
              self.emit_branch_statement(else_id, body, map, &mut else_sink);
              self.else_statement(span, else_sink)
            });
            sink.push(Statement::new_if_statement(
              span,
              test,
              self.block_statement(span, then_sink),
              alternate,
              &self.builder,
            ));
          },
          // Always matches: the `else` is dead. Keep the JS block so the
          // pattern bindings stay scoped to the branch.
          None => {
            sink.push(self.block_statement(span, then_sink));
          },
        }
        self.decode_temps = saved_decode_temps;
      },
    }
  }

  fn emit_branch_statement(
    &mut self,
    branch_id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match body.expr(branch_id).clone() {
      Expr::Block { .. } => {
        self.push_scope();
        self.emit_block_contents(body, map, branch_id, sink, ValueTarget::Discard);
        self.pop_scope();
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let span = span_of(map.expr_range(branch_id));
        self.lower_if_statement(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          body,
          map,
          sink,
        );
      },
      _ => {
        let span = span_of(map.expr_range(branch_id));
        let value = self.lower_expr(body, map, branch_id, sink);
        sink.push(self.expr_statement(span, value));
      },
    }
  }

  /// An `if` in value position (`Assign`) or tail position
  /// (`Return`), sending both branches to `target`.
  fn lower_if_to_target(
    &mut self,
    parts: IfParts,
    target: &ValueTarget,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let IfParts {
      condition,
      then_branch,
      else_branch,
      span,
    } = parts;
    let build_alternate = |emitter: &mut Self| {
      else_branch.map(|else_id| {
        let mut else_sink = Vec::new();
        emitter.emit_branch_to_target(else_id, target.clone(), span, body, map, &mut else_sink);
        emitter.else_statement(span, else_sink)
      })
    };
    match condition {
      IfCondition::Expr(condition) => {
        let test = self.lower_expr(body, map, condition, sink);
        let mut then_sink = Vec::new();
        self.push_scope();
        self.emit_block_contents(body, map, then_branch, &mut then_sink, target.clone());
        self.pop_scope();
        sink.push(Statement::new_if_statement(
          span,
          test,
          self.block_statement(span, then_sink),
          build_alternate(self),
          &self.builder,
        ));
      },
      IfCondition::Let { pattern, value } => {
        let subject = self.fresh_temp();
        let value_expr = self.lower_expr(body, map, value, sink);
        sink.push(self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &subject,
          Some(value_expr),
        ));
        let saved_decode_temps = std::mem::take(&mut self.decode_temps);
        {
          let mut path = Vec::new();
          self.declare_decode_temps(body, map, pattern, &subject, &mut path, sink);
        }
        let test = self.pattern_test(body, map, pattern, &subject, &mut Vec::new(), 0);
        let mut then_sink = Vec::new();
        self.push_scope();
        let mut path = Vec::new();
        self.emit_pattern_bindings(body, map, pattern, &subject, &mut path, &mut then_sink);
        self.emit_block_contents(body, map, then_branch, &mut then_sink, target.clone());
        self.pop_scope();
        match test {
          Some(test) => {
            sink.push(Statement::new_if_statement(
              span,
              test,
              self.block_statement(span, then_sink),
              build_alternate(self),
              &self.builder,
            ));
          },
          None => {
            sink.push(self.block_statement(span, then_sink));
          },
        }
        self.decode_temps = saved_decode_temps;
      },
    }
  }

  fn emit_branch_to_target(
    &mut self,
    branch_id: ExprId,
    target: ValueTarget,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match body.expr(branch_id).clone() {
      Expr::Block { .. } => {
        self.push_scope();
        self.emit_block_contents(body, map, branch_id, sink, target);
        self.pop_scope();
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        self.lower_if_to_target(
          IfParts {
            condition,
            then_branch,
            else_branch,
            span,
          },
          &target,
          body,
          map,
          sink,
        );
      },
      _ => {
        self.emit_value_to(branch_id, target, body, map, sink);
      },
    }
  }

  fn throw_non_exhaustive(&self, span: Span) -> Statement<'a> {
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::from(Expression::new_string_literal(
      span,
      self.alloc("non-exhaustive match"),
      None,
      &self.builder,
    )));
    let error = Expression::new_new_expression(
      span,
      self.ident_expr(span, "Error"),
      None,
      arguments,
      &self.builder,
    );
    Statement::new_throw_statement(span, error, &self.builder)
  }

  fn and_all(&self, span: Span, parts: Vec<Expression<'a>>) -> Expression<'a> {
    parts
      .into_iter()
      .reduce(|acc, part| {
        Expression::new_logical_expression(span, acc, LogicalOperator::And, part, &self.builder)
      })
      .unwrap_or_else(|| Expression::new_boolean_literal(span, true, &self.builder))
  }

  /// The base expression every arm test and binding reads: the
  /// subject itself when it is a plain local/parameter binding (arms
  /// cannot rebind it before their tests run — assignments are
  /// statements, and a guard runs only after its arm's test), and a
  /// fresh temporary holding the evaluated subject otherwise.
  fn subject_base(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    subject: ExprId,
    span: Span,
    sink: &mut Vec<Statement<'a>>,
  ) -> String {
    if self.is_simple_name(body, subject)
      && let Some(Expr::Name(name)) = body.exprs.get(subject.index())
    {
      return self.lookup(name);
    }
    let subject_temp = self.fresh_temp();
    let value = self.lower_expr(body, map, subject, sink);
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &subject_temp,
      Some(value),
    ));
    subject_temp
  }

  /// Evaluates the subject once (or reads it in place, see
  /// `subject_base`), then emits the arms to `target`: assigned,
  /// returned, or as statements. A match inference proved exhaustive
  /// over a concrete type drops the final throw; other matches (an
  /// `Extern`/`Unknown` subject, which must have a catch-all arm)
  /// keep it.
  fn lower_match_into(
    &mut self,
    parts: MatchParts,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let MatchParts {
      id,
      subject,
      arms,
      target,
      span,
    } = parts;
    let exhaustive = self.exhaustive_matches.contains(&id.0);
    let subject_temp = self.subject_base(body, map, subject, span, sink);
    // Decode each nested-`None` level once for the whole match:
    // every arm's tests and bindings read these temporaries.
    let saved_decode_temps = std::mem::take(&mut self.decode_temps);
    for arm in arms {
      let mut path = Vec::new();
      self.declare_decode_temps(body, map, arm.pattern, &subject_temp, &mut path, sink);
    }
    let ctx = MatchCtx {
      subject_temp: &subject_temp,
      target,
      span,
      exhaustive,
    };
    if self.emit_match_switch(arms, &ctx, body, map, sink) {
      // Emitted as a `switch`.
    } else if arms.iter().any(|arm| arm.guard.is_some())
      && !arms
        .iter()
        .all(|arm| arm.guard.is_none() || self.guard_bind_paths(body, arm).is_some())
    {
      // A guard that cannot fold into its arm condition (a binding
      // extracted differently per or-alternative, an impure guard, …)
      // keeps the flagged emission.
      self.emit_match_flagged(arms, &ctx, body, map, sink);
    } else {
      let statements = self.emit_match_chain(arms, &ctx, body, map);
      // An arm emitted without a test (irrefutable, or the last arm of an
      // exhaustive match) declares its bindings directly; keep them in a
      // block so they cannot collide with names of the enclosing scope.
      if matches!(statements.as_slice(), [Statement::IfStatement(_)]) {
        sink.extend(statements);
      } else {
        sink.push(self.block_statement(span, statements));
      }
    }
    self.decode_temps = saved_decode_temps;
  }

  /// The access path of every binding a guarded arm's pattern
  /// introduces, when the guard can fold into the arm condition:
  /// bindings are pure paths from the subject, every or-alternative
  /// extracts a given name from the same path, the guard assigns to
  /// none of them, and the guard lowers without hoisted statements
  /// (a pure expression in the `is_pure` sense — calls included, so a
  /// side-effecting guard still runs exactly once, inside the
  /// short-circuit condition). `None` keeps the flagged emission.
  fn guard_bind_paths(
    &self,
    body: &Body,
    arm: &MatchArm,
  ) -> Option<BTreeMap<String, (String, Vec<PathSeg>)>> {
    let guard = arm.guard?;
    if !self.is_pure(body, guard, 0) {
      return None;
    }
    let mut paths: BTreeMap<String, Vec<PathSeg>> = BTreeMap::new();
    let mut path = Vec::new();
    if !self.collect_guard_paths(body, arm.pattern, &mut path, &mut paths, 0) {
      return None;
    }
    let names: Vec<String> = paths.keys().cloned().collect();
    if names
      .iter()
      .any(|name| assigns_in_expr(body, guard, name, 0))
    {
      return None;
    }
    // An equality on a binding bypasses substitution in its
    // SameValueZero expansion (operands are re-read as identifiers),
    // so it stays flagged.
    if Self::guard_equality_on(body, guard, &names, 0) {
      return None;
    }
    // The subject base is filled in by the caller per arm subject;
    // paths are relative to it (see `emit_match_chain`).
    Some(
      paths
        .into_iter()
        .map(|(name, path)| (name, (String::new(), path)))
        .collect(),
    )
  }

  /// Collects binding → access path for [`Self::guard_bind_paths`],
  /// mirroring `collect_leaf_binds`; or-alternatives must agree on
  /// every name's path.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring collect_leaf_binds"
  )]
  fn collect_guard_paths(
    &self,
    body: &Body,
    pattern: PatternId,
    path: &mut Vec<PathSeg>,
    out: &mut BTreeMap<String, Vec<PathSeg>>,
    depth: usize,
  ) -> bool {
    if depth > 512 {
      return true;
    }
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, .. } | Pattern::Identifier { name, .. }
        if name != "_" && !self.pattern_is_ctor(pattern) =>
        match out.get(&name) {
          Some(existing) if *existing == *path => true,
          Some(_) => false,
          None => {
            out.insert(name, path.clone());
            true
          },
        },
      Pattern::Tuple(elements) => {
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          let ok = self.collect_guard_paths(body, element, path, out, depth + 1);
          path.pop();
          if !ok {
            return false;
          }
        }
        true
      },
      Pattern::Array(elements) => {
        let (pre, post, rest_at) = array_layout(&elements);
        for (index, element) in elements.into_iter().enumerate() {
          match element {
            ArrayPatternElement::Pattern(sub) => {
              if rest_at.is_some() && index > pre {
                path.push(PathSeg::IndexFromEnd(post + pre + 1 - index));
              } else {
                path.push(PathSeg::Index(index));
              }
              let ok = self.collect_guard_paths(body, sub, path, out, depth + 1);
              path.pop();
              if !ok {
                return false;
              }
            },
            ArrayPatternElement::Rest(Some(sub)) => {
              path.push(PathSeg::Slice {
                start: pre,
                trailing: post,
              });
              let ok = self.collect_guard_paths(body, sub, path, out, depth + 1);
              path.pop();
              if !ok {
                return false;
              }
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
        true
      },
      Pattern::Or(alternatives) => {
        for alternative in alternatives {
          let mut alt_out: BTreeMap<String, Vec<PathSeg>> = BTreeMap::new();
          let mut alt_path = path.clone();
          if !self.collect_guard_paths(body, alternative, &mut alt_path, &mut alt_out, depth + 1) {
            return false;
          }
          for (name, alt_path) in alt_out {
            match out.get(&name) {
              Some(existing) if *existing == alt_path => {},
              Some(_) => return false,
              None => {
                out.insert(name, alt_path);
              },
            }
          }
        }
        true
      },
      Pattern::Record { fields, .. } => {
        for field in fields {
          path.push(PathSeg::Key(field.key));
          let ok = self.collect_guard_paths(body, field.pattern, path, out, depth + 1);
          path.pop();
          if !ok {
            return false;
          }
        }
        true
      },
      Pattern::Identifier { .. } => {
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          self.collect_ctor_guard_paths(body, &info, pattern, path, out, depth)
        } else {
          true
        }
      },
      Pattern::PathVariant { fields, .. } => match self.resolved_pattern(pattern).cloned() {
        Some(ResolvedPattern::Constructor(info)) =>
          self.collect_ctor_guard_paths(body, &info, pattern, path, out, depth),
        Some(ResolvedPattern::TypeTest) => fields
          .first()
          .is_none_or(|first| self.collect_guard_paths(body, first.pattern, path, out, depth + 1)),
        _ => true,
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => true,
    }
  }

  fn collect_ctor_guard_paths(
    &self,
    body: &Body,
    info: &togi_hir::VariantPatternInfo,
    pattern: PatternId,
    path: &mut Vec<PathSeg>,
    out: &mut BTreeMap<String, Vec<PathSeg>>,
    depth: usize,
  ) -> bool {
    let seg = self.some_decode_seg(pattern, &info.target);
    if let Some(seg) = seg.clone() {
      path.push(seg);
    }
    let mut ok = true;
    for field in &info.fields {
      if let Some(key) = &field.key {
        path.push(PathSeg::Key(key.clone()));
        ok = self.collect_guard_paths(body, field.pattern, path, out, depth + 1) && ok;
        path.pop();
      } else {
        ok = self.collect_guard_paths(body, field.pattern, path, out, depth + 1) && ok;
      }
    }
    if seg.is_some() {
      path.pop();
    }
    ok
  }

  /// Whether `id` contains an `==`/`!=` on an operand mentioning one
  /// of `names` (see `guard_bind_paths`).
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind, each recursing into sub-expressions"
  )]
  fn guard_equality_on(body: &Body, id: ExprId, names: &[String], depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    let Some(expr) = body.exprs.get(id.index()) else {
      return false;
    };
    match expr.clone() {
      Expr::Binary { op, left, right } =>
        (matches!(op, BinaryOp::Equal | BinaryOp::NotEqual)
          && (Self::expr_mentions(body, left, names, 0)
            || Self::expr_mentions(body, right, names, 0)))
          || Self::guard_equality_on(body, left, names, depth + 1)
          || Self::guard_equality_on(body, right, names, depth + 1),
      Expr::Block { statements, tail } =>
        statements.iter().any(|stmt| match stmt {
          HirStatement::Let {
            init, else_block, ..
          } =>
            Self::guard_equality_on(body, *init, names, depth + 1)
              || else_block.is_some_and(|id| Self::guard_equality_on(body, id, names, depth + 1)),
          HirStatement::Assign { value, .. } =>
            Self::guard_equality_on(body, *value, names, depth + 1),
          HirStatement::Expr(expr) | HirStatement::Return(Some(expr)) =>
            Self::guard_equality_on(body, *expr, names, depth + 1),
          _ => false,
        }) || tail.is_some_and(|tail| Self::guard_equality_on(body, tail, names, depth + 1)),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(condition) =>
            Self::guard_equality_on(body, condition, names, depth + 1),
          IfCondition::Let { value, .. } => Self::guard_equality_on(body, value, names, depth + 1),
        };
        in_condition
          || Self::guard_equality_on(body, then_branch, names, depth + 1)
          || else_branch.is_some_and(|id| Self::guard_equality_on(body, id, names, depth + 1))
      },
      Expr::Match { subject, arms } =>
        Self::guard_equality_on(body, subject, names, depth + 1)
          || arms.iter().any(|arm| {
            arm
              .guard
              .is_some_and(|guard| Self::guard_equality_on(body, guard, names, depth + 1))
              || Self::guard_equality_on(body, arm.body, names, depth + 1)
          }),
      Expr::Closure { body: inner, .. } | Expr::Unsafe(inner) =>
        Self::guard_equality_on(body, inner, names, depth + 1),
      Expr::Pipe { left, right } =>
        Self::guard_equality_on(body, left, names, depth + 1)
          || Self::guard_equality_on(body, right, names, depth + 1),
      Expr::Unary { arg, .. }
      | Expr::Try(arg)
      | Expr::Propagate(arg)
      | Expr::Await(arg)
      | Expr::Spread(arg) => Self::guard_equality_on(body, arg, names, depth + 1),
      Expr::Return(value) =>
        value.is_some_and(|value| Self::guard_equality_on(body, value, names, depth + 1)),
      Expr::Array(elements) | Expr::Tuple(elements) => elements
        .iter()
        .any(|e| Self::guard_equality_on(body, *e, names, depth + 1)),
      Expr::Record { fields } => fields
        .iter()
        .any(|f| Self::guard_equality_on(body, f.value(), names, depth + 1)),
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        matches!(tag, JsxTag::Component(component) if Self::guard_equality_on(body, component, names, depth + 1))
          || attributes
            .iter()
            .any(|a| Self::guard_equality_on(body, a.value(), names, depth + 1))
          || children
            .iter()
            .any(|e| Self::guard_equality_on(body, *e, names, depth + 1))
      },
      Expr::Template { exprs, .. } => exprs
        .iter()
        .any(|e| Self::guard_equality_on(body, *e, names, depth + 1)),
      Expr::Range { start, end, .. } =>
        Self::guard_equality_on(body, start, names, depth + 1)
          || Self::guard_equality_on(body, end, names, depth + 1),
      Expr::New { callee, args } =>
        Self::guard_equality_on(body, callee, names, depth + 1)
          || args
            .iter()
            .any(|a| Self::guard_equality_on(body, *a, names, depth + 1)),
      Expr::Call { callee, args, .. } =>
        Self::guard_equality_on(body, callee, names, depth + 1)
          || args.iter().any(|arg| match arg {
            CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
              Self::guard_equality_on(body, *value, names, depth + 1),
          }),
      Expr::Index { object, index } =>
        Self::guard_equality_on(body, object, names, depth + 1)
          || Self::guard_equality_on(body, index, names, depth + 1),
      Expr::Member { object, .. } => Self::guard_equality_on(body, object, names, depth + 1),
      Expr::Name(_)
      | Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. }
      // Unreachable at emission: `handle` fails the build (effects ticket 02).
      | Expr::Handle { .. } => false,
    }
  }

  /// Whether `id` mentions any of `names` as a bare name.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind, each recursing into sub-expressions"
  )]
  fn expr_mentions(body: &Body, id: ExprId, names: &[String], depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    let Some(expr) = body.exprs.get(id.index()) else {
      return false;
    };
    match expr {
      Expr::Name(name) => names.iter().any(|candidate| candidate == name),
      Expr::Block { statements, tail } =>
        statements.iter().any(|stmt| match stmt {
          HirStatement::Let {
            init, else_block, ..
          } =>
            Self::expr_mentions(body, *init, names, depth + 1)
              || else_block.is_some_and(|id| Self::expr_mentions(body, id, names, depth + 1)),
          HirStatement::Assign { target, value, .. } =>
            Self::expr_mentions(body, *target, names, depth + 1)
              || Self::expr_mentions(body, *value, names, depth + 1),
          HirStatement::Expr(expr) | HirStatement::Return(Some(expr)) =>
            Self::expr_mentions(body, *expr, names, depth + 1),
          _ => false,
        }) || tail.is_some_and(|tail| Self::expr_mentions(body, tail, names, depth + 1)),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        let in_condition = match condition {
          IfCondition::Expr(condition) => Self::expr_mentions(body, *condition, names, depth + 1),
          IfCondition::Let { value, .. } => Self::expr_mentions(body, *value, names, depth + 1),
        };
        in_condition
          || Self::expr_mentions(body, *then_branch, names, depth + 1)
          || else_branch.is_some_and(|else_id| Self::expr_mentions(body, else_id, names, depth + 1))
      },
      Expr::Match { subject, arms } =>
        Self::expr_mentions(body, *subject, names, depth + 1)
          || arms.iter().any(|arm| {
            arm
              .guard
              .is_some_and(|guard| Self::expr_mentions(body, guard, names, depth + 1))
              || Self::expr_mentions(body, arm.body, names, depth + 1)
          }),
      Expr::Closure { body: inner, .. } | Expr::Unsafe(inner) =>
        Self::expr_mentions(body, *inner, names, depth + 1),
      Expr::Binary { left, right, .. } | Expr::Pipe { left, right } =>
        Self::expr_mentions(body, *left, names, depth + 1)
          || Self::expr_mentions(body, *right, names, depth + 1),
      Expr::Unary { arg, .. }
      | Expr::Try(arg)
      | Expr::Propagate(arg)
      | Expr::Await(arg)
      | Expr::Spread(arg) => Self::expr_mentions(body, *arg, names, depth + 1),
      Expr::Return(value) =>
        value.is_some_and(|value| Self::expr_mentions(body, value, names, depth + 1)),
      Expr::Array(elements) | Expr::Tuple(elements) => elements
        .iter()
        .any(|e| Self::expr_mentions(body, *e, names, depth + 1)),
      Expr::Record { fields } => fields
        .iter()
        .any(|f| Self::expr_mentions(body, f.value(), names, depth + 1)),
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        matches!(tag, JsxTag::Component(component) if Self::expr_mentions(body, *component, names, depth + 1))
          || attributes
            .iter()
            .any(|a| Self::expr_mentions(body, a.value(), names, depth + 1))
          || children
            .iter()
            .any(|e| Self::expr_mentions(body, *e, names, depth + 1))
      },
      Expr::Template { exprs, .. } => exprs
        .iter()
        .any(|e| Self::expr_mentions(body, *e, names, depth + 1)),
      Expr::Range { start, end, .. } =>
        Self::expr_mentions(body, *start, names, depth + 1)
          || Self::expr_mentions(body, *end, names, depth + 1),
      Expr::New { callee, args } =>
        Self::expr_mentions(body, *callee, names, depth + 1)
          || args
            .iter()
            .any(|a| Self::expr_mentions(body, *a, names, depth + 1)),
      Expr::Call { callee, args, .. } =>
        Self::expr_mentions(body, *callee, names, depth + 1)
          || args.iter().any(|arg| match arg {
            CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
              Self::expr_mentions(body, *value, names, depth + 1),
          }),
      Expr::Index { object, index } =>
        Self::expr_mentions(body, *object, names, depth + 1)
          || Self::expr_mentions(body, *index, names, depth + 1),
      Expr::Member { object, .. } => Self::expr_mentions(body, *object, names, depth + 1),
      Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Break
      | Expr::Continue
      | Expr::Unsupported { .. }
      // Unreachable at emission: `handle` fails the build (effects ticket 02).
      | Expr::Handle { .. } => false,
    }
  }

  /// Lowers a guard with its arm bindings substituted by their access
  /// paths (see `guard_paths`), returning the guard expression.
  /// Statements a flattening guard hoists (not expected for the pure
  /// guards `guard_bind_paths` admits) land in `hoisted`.
  fn lower_guard_folded(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    arm: &MatchArm,
    subject_temp: &str,
    hoisted: &mut Vec<Statement<'a>>,
  ) -> Option<Expression<'a>> {
    let guard = arm.guard?;
    let mut paths = self.guard_bind_paths(body, arm)?;
    for (base, _) in paths.values_mut() {
      subject_temp.clone_into(base);
    }
    let saved_paths = std::mem::replace(&mut self.guard_paths, paths);
    let saved_depth = self.guard_depth;
    self.guard_depth = self.scopes.len();
    let expr = self.lower_expr(body, map, guard, hoisted);
    self.guard_paths = saved_paths;
    self.guard_depth = saved_depth;
    Some(expr)
  }

  /// Whether any or-pattern appears in `pattern`.
  fn pattern_contains_or(&self, body: &Body, pattern: PatternId, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match body.pattern(pattern).clone() {
      Pattern::Or(_) => true,
      Pattern::Tuple(elements) => elements
        .into_iter()
        .any(|element| self.pattern_contains_or(body, element, depth + 1)),
      Pattern::Array(elements) => elements.into_iter().any(|element| match element {
        ArrayPatternElement::Pattern(sub) | ArrayPatternElement::Rest(Some(sub)) =>
          self.pattern_contains_or(body, sub, depth + 1),
        ArrayPatternElement::Rest(None) => false,
      }),
      Pattern::Record { fields, .. } => fields
        .into_iter()
        .any(|field| self.pattern_contains_or(body, field.pattern, depth + 1)),
      Pattern::Identifier { .. } => {
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          info
            .fields
            .iter()
            .any(|field| self.pattern_contains_or(body, field.pattern, depth + 1))
        } else {
          false
        }
      },
      Pattern::PathVariant { fields, .. } => {
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          info
            .fields
            .iter()
            .any(|field| self.pattern_contains_or(body, field.pattern, depth + 1))
        } else {
          fields
            .into_iter()
            .any(|field| self.pattern_contains_or(body, field.pattern, depth + 1))
        }
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => false,
    }
  }

  /// Whether `pattern` only binds (or ignores) sub-values — no test
  /// beyond the discriminant a `switch` arm already matched on:
  /// bindings, wildcards, tuples and records of those. Array
  /// patterns (length test), literals, nested constructors and type
  /// tests disqualify.
  fn pattern_bind_only(&self, body: &Body, pattern: PatternId, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match body.pattern(pattern).clone() {
      Pattern::Bind { .. } | Pattern::Wildcard | Pattern::Rest => true,
      Pattern::Identifier { .. } => !self.pattern_is_ctor(pattern),
      Pattern::Tuple(elements) => elements
        .into_iter()
        .all(|element| self.pattern_bind_only(body, element, depth + 1)),
      Pattern::Record { fields, .. } => fields
        .into_iter()
        .all(|field| self.pattern_bind_only(body, field.pattern, depth + 1)),
      Pattern::Array(_)
      | Pattern::Or(_)
      | Pattern::Range { .. }
      | Pattern::Literal(_)
      | Pattern::PathVariant { .. }
      | Pattern::Unsupported { .. } => false,
    }
  }

  /// Emits the match as a `switch` when at least three arms test the
  /// same discriminant (an enum tag, or literals of the subject),
  /// no arm has a guard or an or-pattern, and every other arm is a
  /// single catch-all in last position. Returns whether it emitted.
  #[allow(clippy::too_many_lines, reason = "eligibility scan plus case emission")]
  fn emit_match_switch(
    &mut self,
    arms: &[MatchArm],
    ctx: &MatchCtx,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> bool {
    let span = ctx.span;
    // `disc`: `None` = the subject itself, `Some(key)` = `subject.key`.
    let mut disc: Option<Option<String>> = None;
    let mut cases: Vec<Option<Expression<'a>>> = Vec::with_capacity(arms.len());
    let mut discriminant_arms = 0_usize;
    let mut catch_all_at: Option<usize> = None;
    for (index, arm) in arms.iter().enumerate() {
      if arm.guard.is_some() || self.pattern_contains_or(body, arm.pattern, 0) {
        return false;
      }
      let arm_span = span_of(map.pattern_range(arm.pattern));
      let ctor = match body.pattern(arm.pattern).clone() {
        Pattern::Identifier { .. } | Pattern::PathVariant { .. } => {
          match self.resolved_pattern(arm.pattern).cloned() {
            Some(ResolvedPattern::Constructor(info)) => Some(info),
            _ => None,
          }
        },
        _ => None,
      };
      let case_test: Option<Expression<'a>> = match body.pattern(arm.pattern).clone() {
        Pattern::Literal(literal) => {
          discriminant_arms += 1;
          match &disc {
            None => disc = Some(None),
            Some(Some(_)) => return false,
            Some(None) => {},
          }
          Some(self.literal_expr(arm_span, &literal))
        },
        _ if ctor.is_some() => {
          let info = ctor.expect("checked above");
          match info.target.kind {
            ConstructorKind::Variant if self.subject_is_nominal(arm.pattern) => {
              if !info
                .fields
                .iter()
                .all(|field| self.pattern_bind_only(body, field.pattern, 0))
              {
                return false;
              }
              discriminant_arms += 1;
              let arm_disc = if info.target.fields.is_empty() {
                None
              } else {
                Some(info.target.tag.clone())
              };
              match &disc {
                None => disc = Some(arm_disc),
                Some(existing) if *existing == arm_disc => {},
                Some(_) => return false,
              }
              Some(Expression::new_string_literal(
                arm_span,
                self.alloc(&info.target.name),
                None,
                &self.builder,
              ))
            },
            _ => return false,
          }
        },
        _ => {
          // Only a catch-all (a pattern with no test) may sit outside
          // the discriminant group, and only in last position.
          if index + 1 != arms.len()
            || catch_all_at.is_some()
            || self
              .pattern_test(body, map, arm.pattern, ctx.subject_temp, &mut Vec::new(), 0)
              .is_some()
          {
            return false;
          }
          catch_all_at = Some(index);
          None
        },
      };
      cases.push(case_test);
    }
    if discriminant_arms < 3 {
      return false;
    }
    let disc_key = disc.flatten();
    let discriminant = disc_key.as_ref().map_or_else(
      || self.ident_expr(span, ctx.subject_temp),
      |key| self.path_expr(span, ctx.subject_temp, &[PathSeg::Key(key.clone())]),
    );
    let mut switch_cases = ArenaVec::new_in(&self.builder);
    for (arm, case_test) in arms.iter().zip(cases) {
      let arm_span = span_of(map.pattern_range(arm.pattern));
      let mut case_sink = Vec::new();
      self.push_scope();
      let mut path = Vec::new();
      self.emit_pattern_bindings(
        body,
        map,
        arm.pattern,
        ctx.subject_temp,
        &mut path,
        &mut case_sink,
      );
      self.emit_arm_body(arm.body, ctx.target.clone(), body, map, &mut case_sink);
      self.pop_scope();
      let returns = matches!(ctx.target, ValueTarget::Return)
        && matches!(case_sink.last(), Some(Statement::ReturnStatement(_)));
      let mut consequent = ArenaVec::new_in(&self.builder);
      consequent.push(self.block_statement(arm_span, case_sink));
      if !returns {
        consequent.push(Statement::new_break_statement(
          arm_span,
          None,
          &self.builder,
        ));
      }
      switch_cases.push(oxc_ast::ast::SwitchCase::new(
        arm_span,
        case_test,
        consequent,
        &self.builder,
      ));
    }
    if catch_all_at.is_none() && !ctx.exhaustive {
      let mut consequent = ArenaVec::new_in(&self.builder);
      consequent.push(self.throw_non_exhaustive(span));
      switch_cases.push(oxc_ast::ast::SwitchCase::new(
        span,
        None,
        consequent,
        &self.builder,
      ));
    }
    sink.push(Statement::new_switch_statement(
      span,
      discriminant,
      switch_cases,
      &self.builder,
    ));
    true
  }

  /// Arms form a plain `if`/`else if`/`else` chain; a foldable guard
  /// (see `guard_bind_paths`) joins its arm's condition, with the
  /// pattern bindings declared inside the arm body after the test.
  fn emit_match_chain(
    &mut self,
    arms: &[MatchArm],
    ctx: &MatchCtx,
    body: &Body,
    map: &BodySourceMap,
  ) -> Vec<Statement<'a>> {
    let subject_temp = ctx.subject_temp;
    let target = ctx.target.clone();
    let span = ctx.span;
    let Some(arm) = arms.first() else {
      // No arms left: a proven-exhaustive match needs no fallthrough.
      return if ctx.exhaustive {
        Vec::new()
      } else {
        vec![self.throw_non_exhaustive(span)]
      };
    };
    let test = self.pattern_test(body, map, arm.pattern, subject_temp, &mut Vec::new(), 0);
    let mut hoisted: Vec<Statement<'a>> = Vec::new();
    let guard_expr = self.lower_guard_folded(body, map, arm, subject_temp, &mut hoisted);
    let mut then_sink = Vec::new();
    self.push_scope();
    let mut path = Vec::new();
    self.emit_pattern_bindings(
      body,
      map,
      arm.pattern,
      subject_temp,
      &mut path,
      &mut then_sink,
    );
    self.emit_arm_body(arm.body, target, body, map, &mut then_sink);
    self.pop_scope();
    // In a proven-exhaustive match the last arm needs no pattern test:
    // every value that reaches it matches (a guard still gates it).
    let last_of_exhaustive = ctx.exhaustive && arms.len() == 1;
    let condition = if last_of_exhaustive {
      guard_expr
    } else {
      match (test, guard_expr) {
        (Some(test), Some(guard)) => Some(self.and_all(span, vec![test, guard])),
        (Some(test), None) => Some(test),
        (None, guard) => guard,
      }
    };
    if let Some(condition) = condition {
      let else_sink = self.emit_match_chain(&arms[1 ..], ctx, body, map);
      let alternate = (!else_sink.is_empty()).then(|| self.else_statement(span, else_sink));
      let mut statements = hoisted;
      statements.push(Statement::new_if_statement(
        span,
        condition,
        self.block_statement(span, then_sink),
        alternate,
        &self.builder,
      ));
      statements
    } else {
      let mut statements = hoisted;
      statements.extend(then_sink);
      statements
    }
  }

  /// Arms with guards need the pattern bindings in scope for the guard,
  /// so they emit under a `_matched` flag instead of an else chain:
  /// bindings first, then `if (guard) { body; _matched = true }`.
  fn emit_match_flagged(
    &mut self,
    arms: &[MatchArm],
    ctx: &MatchCtx,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let subject_temp = ctx.subject_temp;
    let target = ctx.target.clone();
    let span = ctx.span;
    let matched = self.fresh_temp();
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &matched,
      Some(Expression::new_boolean_literal(span, false, &self.builder)),
    ));
    for arm in arms {
      let arm_span = span_of(map.pattern_range(arm.pattern));
      let test = self.pattern_test(body, map, arm.pattern, subject_temp, &mut Vec::new(), 0);
      let mut arm_sink = Vec::new();
      self.push_scope();
      let mut path = Vec::new();
      self.emit_pattern_bindings(
        body,
        map,
        arm.pattern,
        subject_temp,
        &mut path,
        &mut arm_sink,
      );
      if let Some(guard) = arm.guard {
        let guard_expr = self.lower_expr(body, map, guard, &mut arm_sink);
        let mut body_sink = Vec::new();
        self.emit_arm_body(arm.body, target.clone(), body, map, &mut body_sink);
        body_sink.push(self.assign_to(
          arm_span,
          &matched,
          Expression::new_boolean_literal(arm_span, true, &self.builder),
        ));
        arm_sink.push(Statement::new_if_statement(
          arm_span,
          guard_expr,
          self.block_statement(arm_span, body_sink),
          None,
          &self.builder,
        ));
      } else {
        self.emit_arm_body(arm.body, target.clone(), body, map, &mut arm_sink);
        arm_sink.push(self.assign_to(
          arm_span,
          &matched,
          Expression::new_boolean_literal(arm_span, true, &self.builder),
        ));
      }
      self.pop_scope();
      let not_matched = Expression::new_unary_expression(
        arm_span,
        UnaryOperator::LogicalNot,
        self.ident_expr(arm_span, &matched),
        &self.builder,
      );
      let condition = match test {
        Some(test) => self.and_all(arm_span, vec![not_matched, test]),
        None => not_matched,
      };
      sink.push(Statement::new_if_statement(
        arm_span,
        condition,
        self.block_statement(arm_span, arm_sink),
        None,
        &self.builder,
      ));
    }
    if !ctx.exhaustive {
      let not_matched = Expression::new_unary_expression(
        span,
        UnaryOperator::LogicalNot,
        self.ident_expr(span, &matched),
        &self.builder,
      );
      sink.push(Statement::new_if_statement(
        span,
        not_matched,
        self.block_statement(span, vec![self.throw_non_exhaustive(span)]),
        None,
        &self.builder,
      ));
    }
  }

  fn emit_arm_body(
    &mut self,
    body_id: ExprId,
    target: ValueTarget,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    match body.expr(body_id).clone() {
      Expr::Block { .. } => {
        self.push_inline_scope();
        self.emit_block_contents(body, map, body_id, sink, target);
        self.pop_scope();
      },
      _ => self.emit_value_to(body_id, target, body, map, sink),
    }
  }

  /// `expr?` (ADR-0013 companion): `?` early-returns on
  /// `None`/`Err`. Inference typed the operand (see
  /// `BodyTypes::propagates`), so only the one check its type
  /// calls for is emitted: an `Option` tests `== null` and
  /// returns `undefined` (decoding a nested-`None` payload, see
  /// ADR-0015); a `Result` tests `.ok === false` and returns the
  /// `Err` object itself. An opaque (`Extern`/`Unknown`) operand
  /// keeps the runtime shape test as a fallback.
  fn lower_propagate(
    &mut self,
    id: ExprId,
    argument: ExprId,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let result = self.fresh_temp();
    sink.push(self.declare_temp(span, &result));
    self.lower_propagate_to(
      PropagateParts {
        id,
        argument,
        target: &result,
        span,
      },
      body,
      map,
      sink,
    );
    self.ident_expr(span, &result)
  }

  /// `lower_propagate` writing its unwrapped value straight to the
  /// already-declared `target`, instead of a fresh result temporary
  /// the caller then copies (`target = _t`). A plain-name operand is
  /// tested in place — reading it repeatedly is side-effect free and
  /// nothing between the tests assigns to it — so it needs no
  /// operand temporary either; any other operand is evaluated once
  /// into one (a `.try` operand writes that temporary directly).
  fn lower_propagate_to(
    &mut self,
    parts: PropagateParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let PropagateParts {
      id,
      argument,
      target,
      span,
    } = parts;
    let mut temp = if self.is_simple_name(body, argument)
      && let Some(Expr::Name(name)) = body.exprs.get(argument.index())
    {
      self.lookup(name)
    } else {
      String::new()
    };
    if temp.is_empty() {
      temp = self.fresh_temp();
      sink.push(self.declare_temp(span, &temp));
      self.assign_expr_to(argument, &temp, body, map, sink);
    }
    let kind = self
      .propagates
      .get(&id.0)
      .copied()
      .unwrap_or(togi_types::PropagateKind::Dynamic);
    match kind {
      togi_types::PropagateKind::Option => {
        let mut block = Vec::new();
        self.emit_return_into(span, None, body, map, &mut block);
        let return_none_block = self.block_statement(span, block);
        let is_null = Expression::new_binary_expression(
          span,
          self.ident_expr(span, &temp),
          BinaryOperator::Equality,
          Expression::new_null_literal(span, &self.builder),
          &self.builder,
        );
        sink.push(Statement::new_if_statement(
          span,
          is_null,
          return_none_block,
          None,
          &self.builder,
        ));
        let payload_ty = self
          .expr_types
          .get(&argument.0)
          .and_then(togi_types::Type::option_inner)
          .unwrap_or_else(togi_types::Type::unknown);
        let value = self.decode_option_expr(span, &payload_ty, || self.ident_expr(span, &temp));
        sink.push(self.assign_to(span, target, value));
      },
      togi_types::PropagateKind::Result => {
        let is_err = Expression::new_binary_expression(
          span,
          self.member_expr(span, self.ident_expr(span, &temp), "ok"),
          BinaryOperator::StrictEquality,
          Expression::new_boolean_literal(span, false, &self.builder),
          &self.builder,
        );
        let mut block = Vec::new();
        self.emit_return_into(
          span,
          Some(self.ident_expr(span, &temp)),
          body,
          map,
          &mut block,
        );
        sink.push(Statement::new_if_statement(
          span,
          is_err,
          self.block_statement(span, block),
          None,
          &self.builder,
        ));
        let value = self.member_expr(span, self.ident_expr(span, &temp), "value");
        sink.push(self.assign_to(span, target, value));
      },
      togi_types::PropagateKind::Dynamic => {
        self.lower_propagate_dynamic(span, &temp, target, body, map, sink);
      },
    }
  }

  /// The runtime-shape fallback for an opaque (`Extern`/`Unknown`)
  /// `?` operand: `null` returns `undefined`; an object with a
  /// boolean `ok` unwraps as a `Result`, returning the `Err`
  /// object itself on failure; anything else passes through.
  fn lower_propagate_dynamic(
    &mut self,
    span: Span,
    temp: &str,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let mut none_block = Vec::new();
    self.emit_return_into(span, None, body, map, &mut none_block);
    let is_null = Expression::new_binary_expression(
      span,
      self.ident_expr(span, temp),
      BinaryOperator::Equality,
      Expression::new_null_literal(span, &self.builder),
      &self.builder,
    );
    sink.push(Statement::new_if_statement(
      span,
      is_null,
      self.block_statement(span, none_block),
      None,
      &self.builder,
    ));
    let is_err = self.result_test(span, temp, Some(false));
    let mut err_block = Vec::new();
    self.emit_return_into(
      span,
      Some(self.ident_expr(span, temp)),
      body,
      map,
      &mut err_block,
    );
    sink.push(Statement::new_if_statement(
      span,
      is_err,
      self.block_statement(span, err_block),
      None,
      &self.builder,
    ));
    let is_result = self.result_test(span, temp, None);
    let value = self.member_expr(span, self.ident_expr(span, temp), "value");
    sink.push(self.assign_to(
      span,
      target,
      self.conditional_expr(span, is_result, value, self.ident_expr(span, temp)),
    ));
  }

  /// `typeof temp === 'object' && temp !== null && typeof temp.ok ===
  /// 'boolean'` (`&& temp.ok === want` when `want` is given).
  fn result_test(&self, span: Span, temp: &str, want: Option<bool>) -> Expression<'a> {
    let ok_member = || {
      let property = IdentifierName::new(span, self.ident("ok"), &self.builder);
      Expression::new_static_member_expression(
        span,
        self.ident_expr(span, temp),
        property,
        false,
        &self.builder,
      )
    };
    let mut parts = vec![
      self.typeof_is(span, self.ident_expr(span, temp), "object"),
      self.not_null(span, self.ident_expr(span, temp)),
      self.typeof_is(span, ok_member(), "boolean"),
    ];
    if let Some(want) = want {
      parts.push(Expression::new_binary_expression(
        span,
        ok_member(),
        BinaryOperator::StrictEquality,
        Expression::new_boolean_literal(span, want, &self.builder),
        &self.builder,
      ));
    }
    self.and_all(span, parts)
  }

  /// `expr.await` (ADR-0007): an oxc `AwaitExpression` in the current
  /// sink. Hoisted statements from the operand (flattened `if`/`match`
  /// subjects) land in the same sink first, so `.await.try` keeps the
  /// whole await inside the `try` block and catches the rejection.
  fn lower_await(
    &mut self,
    argument: ExprId,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let argument = self.lower_expr(body, map, argument, sink);
    Expression::new_await_expression(span, argument, &self.builder)
  }

  /// `expr.try` (ADR-0013): an inline `try`/`catch` producing a
  /// `Result`: `{ ok: true, value }` on success, `{ ok: false, error }`
  /// with whatever was thrown (Error or not) on failure.
  fn lower_try(
    &mut self,
    argument: ExprId,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let result = self.fresh_temp();
    sink.push(self.declare_temp(span, &result));
    self.lower_try_to(argument, span, &result, body, map, sink);
    self.ident_expr(span, &result)
  }

  /// `lower_try` writing its `Result` straight to the
  /// already-declared `target`, instead of a fresh temporary the
  /// caller then copies (`target = _t`).
  fn lower_try_to(
    &mut self,
    argument: ExprId,
    span: Span,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let mut try_sink = Vec::new();
    let value = self.lower_expr(body, map, argument, &mut try_sink);
    try_sink.push(self.assign_to(
      span,
      target,
      self.make_object(span, vec![
        (
          "ok".to_owned(),
          Expression::new_boolean_literal(span, true, &self.builder),
        ),
        ("value".to_owned(), value),
      ]),
    ));
    let error_name = self.fresh_temp();
    let catch_sink = vec![self.assign_to(
      span,
      target,
      self.make_object(span, vec![
        (
          "ok".to_owned(),
          Expression::new_boolean_literal(span, false, &self.builder),
        ),
        ("error".to_owned(), self.ident_expr(span, &error_name)),
      ]),
    )];
    let block_boxed = |emitter: &Self, statements: Vec<Statement<'a>>| {
      let mut arena = ArenaVec::new_in(&emitter.builder);
      for statement in statements {
        arena.push(statement);
      }
      oxc_ast::ast::BlockStatement::boxed(span, arena, &emitter.builder)
    };
    let param = oxc_ast::ast::CatchParameter::new(
      span,
      BindingPattern::new_binding_identifier(span, self.ident(&error_name), &self.builder),
      None,
      &self.builder,
    );
    let handler = oxc_ast::ast::CatchClause::boxed(
      span,
      Some(param),
      block_boxed(self, catch_sink),
      &self.builder,
    );
    sink.push(Statement::new_try_statement(
      span,
      block_boxed(self, try_sink),
      Some(handler),
      None,
      &self.builder,
    ));
  }

  /// A block that is a single tail expression (a ternary branch).
  fn branch_tail(body: &Body, branch_id: ExprId) -> Option<ExprId> {
    match body.exprs.get(branch_id.index()) {
      Some(Expr::Block { statements, tail }) if statements.is_empty() => *tail,
      _ => None,
    }
  }

  /// The parts of a ternary-eligible `if`: plain-expression condition,
  /// single-tail-expression branches, `else if` chains allowed.
  fn ternary_parts(&self, body: &Body, id: ExprId) -> Option<(ExprId, ExprId, Option<ExprId>)> {
    let Expr::If {
      condition: IfCondition::Expr(condition),
      then_branch,
      else_branch,
    } = body.exprs.get(id.index())?
    else {
      return None;
    };
    let (condition, then_branch, else_branch) = (*condition, *then_branch, *else_branch);
    if !self.is_pure(body, condition, 0) {
      return None;
    }
    let then_tail = Self::branch_tail(body, then_branch)?;
    if !self.is_pure(body, then_tail, 0) {
      return None;
    }
    if let Some(else_id) = else_branch {
      match body.exprs.get(else_id.index()) {
        Some(Expr::Block { .. }) => {
          let tail = Self::branch_tail(body, else_id)?;
          if !self.is_pure(body, tail, 0) {
            return None;
          }
        },
        Some(Expr::If { .. }) => {
          self.ternary_parts(body, else_id)?;
        },
        _ => return None,
      }
    }
    Some((condition, then_tail, else_branch))
  }

  /// Whether `id` can be lowered as a pure JavaScript expression (no
  /// statements hoisted into the sink, no repeated evaluation).
  fn is_pure(&self, body: &Body, id: ExprId, depth: usize) -> bool {
    if depth > 512 {
      return false;
    }
    match body.exprs.get(id.index()) {
      Some(Expr::Name(_)) => self.never_kind_of(id).is_none(),
      Some(
        Expr::StringLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::Closure { .. }
        | Expr::Path(_),
      ) => true,
      Some(Expr::Member { object, .. }) => self.is_pure(body, *object, depth + 1),
      Some(Expr::Index { object, index }) =>
        self.is_pure(body, *object, depth + 1) && self.is_pure(body, *index, depth + 1),
      Some(Expr::Call { callee, args, .. }) => {
        // Intrinsic methods, specially-encoded `Some` calls and
        // presence-checked member calls emit statements into the
        // sink, so they are never pure expressions (a ternary or
        // `let` inlining them would hoist those statements).
        if self.intrinsic_calls.contains_key(&id.0)
          || self.special_member_payload(body, *callee).is_some()
          || self
            .some_payloads
            .get(&id.0)
            .is_some_and(togi_types::Type::may_be_empty)
        {
          return false;
        }
        self.never_kind_of(*callee).is_none()
          && !matches!(
            self.expr_resolved.get(&callee.0),
            Some(ResolvedExpr::InspectBuiltin)
          )
          && self.is_pure(body, *callee, depth + 1)
          && args.iter().all(|arg| match arg {
            CallArg::Positional(value) | CallArg::Spread(value) | CallArg::Named { value, .. } =>
              self.is_pure(body, *value, depth + 1),
          })
      },
      Some(Expr::New { callee, args }) =>
        self.is_pure(body, *callee, depth + 1)
          && args.iter().all(|arg| self.is_pure(body, *arg, depth + 1)),
      Some(Expr::Binary { op, left, right }) => {
        if matches!(op, BinaryOp::Equal | BinaryOp::NotEqual)
          && !Self::is_non_nan_literal(body, *left)
          && !Self::is_non_nan_literal(body, *right)
        {
          // The SameValueZero expansion evaluates operands more than
          // once unless they are simple names.
          return self.is_pure(body, *left, depth + 1)
            && self.is_pure(body, *right, depth + 1)
            && self.is_simple_name(body, *left)
            && self.is_simple_name(body, *right);
        }
        self.is_pure(body, *left, depth + 1) && self.is_pure(body, *right, depth + 1)
      },
      Some(Expr::Unary { arg, .. } | Expr::Await(arg) | Expr::Spread(arg)) =>
        self.is_pure(body, *arg, depth + 1),
      Some(Expr::Array(elements) | Expr::Tuple(elements)) =>
        elements.iter().all(|e| self.is_pure(body, *e, depth + 1)),
      Some(Expr::Record { fields }) => fields
        .iter()
        .all(|f| self.is_pure(body, f.value(), depth + 1)),
      Some(Expr::Jsx {
        tag,
        attributes,
        children,
      }) =>
        matches!(tag, JsxTag::Component(component) if self.is_pure(body, *component, depth + 1))
          && attributes
            .iter()
            .all(|a| self.is_pure(body, a.value(), depth + 1))
          && children.iter().all(|e| self.is_pure(body, *e, depth + 1)),
      Some(Expr::Template { exprs, .. }) => exprs.iter().all(|e| self.is_pure(body, *e, depth + 1)),
      Some(Expr::Pipe { left, right }) =>
        self.is_pure(body, *left, depth + 1) && self.is_pure(body, *right, depth + 1),
      Some(Expr::If { .. }) => self.ternary_parts(body, id).is_some(),
      Some(
        Expr::Block { .. }
        | Expr::Range { .. }
        | Expr::Unsafe(_)
        | Expr::Match { .. }
        | Expr::Try(_)
        | Expr::Propagate(_)
        | Expr::Return(_)
        | Expr::Break
        | Expr::Continue
        | Expr::Unsupported { .. }
        | Expr::Handle { .. },
      )
      | None => false,
    }
  }

  /// A plain name reference codegen can re-emit verbatim. A classified
  /// constructor name is not one: it lowers to a value, so equality
  /// temp-binds it like any other operand.
  fn is_simple_name(&self, body: &Body, id: ExprId) -> bool {
    matches!(body.exprs.get(id.index()), Some(Expr::Name(_))) && self.ctor_of_expr(id).is_none()
  }

  fn is_non_nan_literal(body: &Body, id: ExprId) -> bool {
    match body.exprs.get(id.index()) {
      Some(Expr::StringLiteral(_) | Expr::BooleanLiteral(_) | Expr::NumberLiteral(_)) => true,
      Some(Expr::Unary {
        op: UnaryOp::Negate | UnaryOp::Plus,
        arg,
      }) => matches!(body.exprs.get(arg.index()), Some(Expr::NumberLiteral(_))),
      _ => false,
    }
  }

  /// The `#[derive(Eq)]` shape of `ty`'s nominal declaration, if any,
  /// with the use's type arguments substituted for the declaration's
  /// generic parameters (so `Box<Array<Int>>` compares its field
  /// structurally, not by reference).
  fn eq_shape_for(&self, ty: &togi_types::Type) -> Option<EqShape> {
    let togi_types::TypeData::Nominal { decl, args, .. } = ty.data() else {
      return None;
    };
    let shape = self
      .eq_shapes
      .get(&(decl.module.clone(), decl.name.clone()))?
      .clone();
    let generic_params = match &shape {
      EqShape::Struct { generic_params, .. } | EqShape::Enum { generic_params, .. } =>
        generic_params.clone(),
    };
    if generic_params.is_empty() || args.is_empty() {
      return Some(shape);
    }
    let subst_params = generic_params.clone();
    let substitute =
      |field_ty: &togi_types::Type| substitute_type_params(field_ty, &subst_params, args, 0);
    Some(match shape {
      EqShape::Struct { fields, .. } => EqShape::Struct {
        generic_params,
        fields: fields
          .iter()
          .map(|(key, field_ty)| (key.clone(), substitute(field_ty)))
          .collect(),
      },
      EqShape::Enum { tag, variants, .. } => EqShape::Enum {
        generic_params,
        tag,
        variants: variants
          .iter()
          .map(|(variant, fields)| {
            (
              variant.clone(),
              fields
                .iter()
                .map(|(key, field_ty)| (key.clone(), substitute(field_ty)))
                .collect(),
            )
          })
          .collect(),
      },
    })
  }

  /// Whether `ty` compares structurally under `==`: a core
  /// composite (`Option`/`Result`/`Array`/tuple/record) or a
  /// nominal deriving `Eq`. Everything else keeps `SameValueZero`.
  fn needs_structural_eq(&self, ty: &togi_types::Type) -> bool {
    use togi_types::TypeData;
    match ty.data() {
      TypeData::Array(_)
      | TypeData::Tuple(_)
      | TypeData::Record { .. }
      | TypeData::Set(_)
      | TypeData::Map(..) => true,
      TypeData::Nominal { decl, .. } if decl.module == "core" => {
        matches!(decl.name.as_str(), "Option" | "Result")
      },
      TypeData::Nominal { .. } => self.eq_shape_for(ty).is_some(),
      _ => false,
    }
  }

  /// Rebuilds an [`EqOperand`] path as a fresh JS expression.
  fn eq_operand_expr(&self, span: Span, operand: &EqOperand) -> Expression<'a> {
    match operand {
      EqOperand::Name(name) => self.ident_expr(span, name),
      EqOperand::Field(base, key) => self.member_expr(span, self.eq_operand_expr(span, base), key),
      EqOperand::Index(base, index) => Expression::new_computed_member_expression(
        span,
        self.eq_operand_expr(span, base),
        self.lower_number(span, &index.to_string()),
        false,
        &self.builder,
      ),
      EqOperand::IndexName(base, index) => Expression::new_computed_member_expression(
        span,
        self.eq_operand_expr(span, base),
        self.ident_expr(span, index),
        false,
        &self.builder,
      ),
      EqOperand::Call(base, method, arg) => self.call_expr(
        span,
        self.member_expr(span, self.eq_operand_expr(span, base), method),
        vec![self.eq_operand_expr(span, arg)],
      ),
    }
  }

  /// `a === b` for rebuilt operands.
  fn strict_eq_expr(&self, span: Span, l: &EqOperand, r: &EqOperand) -> Expression<'a> {
    Expression::new_binary_expression(
      span,
      self.eq_operand_expr(span, l),
      BinaryOperator::StrictEquality,
      self.eq_operand_expr(span, r),
      &self.builder,
    )
  }

  /// `SameValueZero` equality (`a === b || (a !== a && b !== b)`),
  /// inline (ADR-0025).
  fn same_value_zero_expr(&self, span: Span, l: &EqOperand, r: &EqOperand) -> Expression<'a> {
    let eq = self.strict_eq_expr(span, l, r);
    let l_nan = Expression::new_binary_expression(
      span,
      self.eq_operand_expr(span, l),
      BinaryOperator::StrictInequality,
      self.eq_operand_expr(span, l),
      &self.builder,
    );
    let r_nan = Expression::new_binary_expression(
      span,
      self.eq_operand_expr(span, r),
      BinaryOperator::StrictInequality,
      self.eq_operand_expr(span, r),
      &self.builder,
    );
    let both_nan =
      Expression::new_logical_expression(span, l_nan, LogicalOperator::And, r_nan, &self.builder);
    Expression::new_logical_expression(span, eq, LogicalOperator::Or, both_nan, &self.builder)
  }

  /// The discriminant of an enum operand: the bare string for a
  /// fieldless variant, `value[tag]` for a variant with data.
  fn eq_disc_expr(&self, span: Span, operand: &EqOperand, tag: &str) -> Expression<'a> {
    let is_string = Expression::new_binary_expression(
      span,
      Expression::new_unary_expression(
        span,
        UnaryOperator::Typeof,
        self.eq_operand_expr(span, operand),
        &self.builder,
      ),
      BinaryOperator::StrictEquality,
      Expression::new_string_literal(span, self.alloc("string"), None, &self.builder),
      &self.builder,
    );
    self.conditional_expr(
      span,
      is_string,
      self.eq_operand_expr(span, operand),
      self.member_expr(span, self.eq_operand_expr(span, operand), tag),
    )
  }

  /// Whether values of `ty` compare soundly with `===`/`Set.has`
  /// (SameValueZero): the scalar shapes. Anything heap-shaped (and
  /// anything opaque) takes the element-wise structural search.
  fn eq_primitive_ty(ty: &togi_types::Type) -> bool {
    use togi_types::TypeData;
    matches!(
      ty.data(),
      TypeData::Int
        | TypeData::Number
        | TypeData::Str
        | TypeData::Bool
        | TypeData::BigInt
        | TypeData::Unit
        | TypeData::Literal(_)
    )
  }

  /// `[...<operand>]`: the iterable operand (a `Set`/`Map`) as an
  /// array, for `every`/`some` searches.
  fn spread_operand_expr(&self, span: Span, operand: &EqOperand) -> Expression<'a> {
    let mut elements = ArenaVec::new_in(&self.builder);
    elements.push(ArrayExpressionElement::new_spread_element(
      span,
      self.eq_operand_expr(span, operand),
      &self.builder,
    ));
    Expression::new_array_expression(span, elements, &self.builder)
  }

  /// `(param) => body`: a one-parameter arrow for an equality search.
  fn one_param_arrow(&self, span: Span, param: &str, body: Expression<'a>) -> Expression<'a> {
    let formal = self.formal_params(&[param.to_owned()], &[], span);
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(body),
      &self.builder,
    )
  }

  /// Structural equality for `#[derive(Eq)]` values (ADR-0009):
  /// discriminant tag plus each field recursively, `SameValueZero` on
  /// numbers. Types without a derived shape fall back to `===`.
  #[allow(clippy::too_many_lines, reason = "one arm per compared type shape")]
  fn eq_expr(
    &mut self,
    span: Span,
    ty: &togi_types::Type,
    l: &EqOperand,
    r: &EqOperand,
    depth: usize,
  ) -> Expression<'a> {
    use togi_types::TypeData;
    if depth > 64 {
      return self.strict_eq_expr(span, l, r);
    }
    match ty.data() {
      TypeData::Int | TypeData::Number => self.same_value_zero_expr(span, l, r),
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Option" => {
        let inner = args
          .first()
          .cloned()
          .unwrap_or_else(togi_types::Type::unknown);
        let both_none = self.and_all(span, vec![
          Expression::new_binary_expression(
            span,
            self.eq_operand_expr(span, l),
            BinaryOperator::StrictEquality,
            self.undefined_expr(span),
            &self.builder,
          ),
          Expression::new_binary_expression(
            span,
            self.eq_operand_expr(span, r),
            BinaryOperator::StrictEquality,
            self.undefined_expr(span),
            &self.builder,
          ),
        ]);
        // The payload comparison must only run when both sides are
        // `Some`: a composite payload comparison dereferences its
        // operands (`length`, fields, indexes), which throws on the
        // `undefined` of a `None` opposite a `Some([1])`.
        let both_some = self.and_all(span, vec![
          Expression::new_binary_expression(
            span,
            self.eq_operand_expr(span, l),
            BinaryOperator::StrictInequality,
            self.undefined_expr(span),
            &self.builder,
          ),
          Expression::new_binary_expression(
            span,
            self.eq_operand_expr(span, r),
            BinaryOperator::StrictInequality,
            self.undefined_expr(span),
            &self.builder,
          ),
        ]);
        let inner_eq = self.eq_expr(span, &inner, l, r, depth + 1);
        let both_some_eq = Expression::new_logical_expression(
          span,
          both_some,
          LogicalOperator::And,
          inner_eq,
          &self.builder,
        );
        Expression::new_logical_expression(
          span,
          both_none,
          LogicalOperator::Or,
          both_some_eq,
          &self.builder,
        )
      },
      TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Result" => {
        let ok_ty = args
          .first()
          .cloned()
          .unwrap_or_else(togi_types::Type::unknown);
        let err_ty = args
          .get(1)
          .cloned()
          .unwrap_or_else(togi_types::Type::unknown);
        let ok_eq = Expression::new_binary_expression(
          span,
          self.member_expr(span, self.eq_operand_expr(span, l), "ok"),
          BinaryOperator::StrictEquality,
          self.member_expr(span, self.eq_operand_expr(span, r), "ok"),
          &self.builder,
        );
        let value_eq = self.eq_expr(
          span,
          &ok_ty,
          &EqOperand::Field(Box::new(l.clone()), "value".to_owned()),
          &EqOperand::Field(Box::new(r.clone()), "value".to_owned()),
          depth + 1,
        );
        let error_eq = self.eq_expr(
          span,
          &err_ty,
          &EqOperand::Field(Box::new(l.clone()), "error".to_owned()),
          &EqOperand::Field(Box::new(r.clone()), "error".to_owned()),
          depth + 1,
        );
        let branch = self.conditional_expr(
          span,
          self.member_expr(span, self.eq_operand_expr(span, l), "ok"),
          value_eq,
          error_eq,
        );
        self.and_all(span, vec![ok_eq, branch])
      },
      TypeData::Nominal { .. } => {
        let Some(shape) = self.eq_shape_for(ty) else {
          return self.strict_eq_expr(span, l, r);
        };
        match shape {
          EqShape::Struct { fields, .. } => {
            if fields.is_empty() {
              return Expression::new_boolean_literal(span, true, &self.builder);
            }
            let mut parts = Vec::new();
            for (key, field_ty) in &fields {
              if key.is_empty() {
                parts.push(self.eq_expr(span, field_ty, l, r, depth + 1));
              } else {
                parts.push(self.eq_expr(
                  span,
                  field_ty,
                  &EqOperand::Field(Box::new(l.clone()), key.clone()),
                  &EqOperand::Field(Box::new(r.clone()), key.clone()),
                  depth + 1,
                ));
              }
            }
            self.and_all(span, parts)
          },
          EqShape::Enum { tag, variants, .. } => {
            if variants.iter().all(|(_, fields)| fields.is_empty()) {
              return self.strict_eq_expr(span, l, r);
            }
            let mut alternate = Expression::new_boolean_literal(span, false, &self.builder);
            for (variant_name, fields) in variants.iter().rev() {
              let disc_eq = |emitter: &Self, operand: &EqOperand| {
                Expression::new_binary_expression(
                  span,
                  emitter.eq_disc_expr(span, operand, &tag),
                  BinaryOperator::StrictEquality,
                  Expression::new_string_literal(
                    span,
                    emitter.alloc(variant_name),
                    None,
                    &emitter.builder,
                  ),
                  &emitter.builder,
                )
              };
              let condition = self.and_all(span, vec![disc_eq(self, l), disc_eq(self, r)]);
              let consequent = if fields.is_empty() {
                Expression::new_boolean_literal(span, true, &self.builder)
              } else {
                let mut parts = Vec::new();
                for (key, field_ty) in fields {
                  parts.push(self.eq_expr(
                    span,
                    field_ty,
                    &EqOperand::Field(Box::new(l.clone()), key.clone()),
                    &EqOperand::Field(Box::new(r.clone()), key.clone()),
                    depth + 1,
                  ));
                }
                self.and_all(span, parts)
              };
              alternate = self.conditional_expr(span, condition, consequent, alternate);
            }
            alternate
          },
        }
      },
      TypeData::Array(elem) => {
        let elem = (**elem).clone();
        let length_eq = Expression::new_binary_expression(
          span,
          self.member_expr(span, self.eq_operand_expr(span, l), "length"),
          BinaryOperator::StrictEquality,
          self.member_expr(span, self.eq_operand_expr(span, r), "length"),
          &self.builder,
        );
        let elem_name = self.fresh_temp();
        let index_name = self.fresh_temp();
        let body = self.eq_expr(
          span,
          &elem,
          &EqOperand::Name(elem_name.clone()),
          &EqOperand::IndexName(Box::new(r.clone()), index_name.clone()),
          depth + 1,
        );
        let formal = self.formal_params(&[elem_name, index_name], &[], span);
        let arrow = Expression::new_arrow_function_expression(
          span,
          false,
          None,
          formal,
          None,
          ArrowFunctionBody::from(body),
          &self.builder,
        );
        let every = self.call_expr(
          span,
          self.member_expr(span, self.eq_operand_expr(span, l), "every"),
          vec![arrow],
        );
        self.and_all(span, vec![length_eq, every])
      },
      TypeData::Tuple(elems) => {
        if elems.is_empty() {
          return Expression::new_boolean_literal(span, true, &self.builder);
        }
        let mut parts = Vec::new();
        for (index, elem_ty) in elems.iter().enumerate() {
          parts.push(self.eq_expr(
            span,
            elem_ty,
            &EqOperand::Index(Box::new(l.clone()), index),
            &EqOperand::Index(Box::new(r.clone()), index),
            depth + 1,
          ));
        }
        self.and_all(span, parts)
      },
      TypeData::Record { fields, .. } => {
        if fields.is_empty() {
          return Expression::new_boolean_literal(span, true, &self.builder);
        }
        let mut parts = Vec::new();
        for (name, field_ty) in fields {
          parts.push(self.eq_expr(
            span,
            field_ty,
            &EqOperand::Field(Box::new(l.clone()), name.clone()),
            &EqOperand::Field(Box::new(r.clone()), name.clone()),
            depth + 1,
          ));
        }
        self.and_all(span, parts)
      },
      TypeData::Set(elem) => {
        let elem = (**elem).clone();
        let size_eq = Expression::new_binary_expression(
          span,
          self.member_expr(span, self.eq_operand_expr(span, l), "size"),
          BinaryOperator::StrictEquality,
          self.member_expr(span, self.eq_operand_expr(span, r), "size"),
          &self.builder,
        );
        let elem_name = self.fresh_temp();
        // Primitive elements match by identity (`Set.has`, which is
        // SameValueZero, so `NaN` matches); composites match any
        // structurally equal element of the other set.
        let body = if Self::eq_primitive_ty(&elem) {
          self.call_expr(
            span,
            self.member_expr(span, self.eq_operand_expr(span, r), "has"),
            vec![self.ident_expr(span, &elem_name)],
          )
        } else {
          let other_name = self.fresh_temp();
          let inner = self.eq_expr(
            span,
            &elem,
            &EqOperand::Name(elem_name.clone()),
            &EqOperand::Name(other_name.clone()),
            depth + 1,
          );
          let some_arrow = self.one_param_arrow(span, &other_name, inner);
          self.call_expr(
            span,
            self.member_expr(span, self.spread_operand_expr(span, r), "some"),
            vec![some_arrow],
          )
        };
        let every_arrow = self.one_param_arrow(span, &elem_name, body);
        let every = self.call_expr(
          span,
          self.member_expr(span, self.spread_operand_expr(span, l), "every"),
          vec![every_arrow],
        );
        self.and_all(span, vec![size_eq, every])
      },
      TypeData::Map(key_ty, value_ty) => {
        let key_ty = (**key_ty).clone();
        let value_ty = (**value_ty).clone();
        let size_eq = Expression::new_binary_expression(
          span,
          self.member_expr(span, self.eq_operand_expr(span, l), "size"),
          BinaryOperator::StrictEquality,
          self.member_expr(span, self.eq_operand_expr(span, r), "size"),
          &self.builder,
        );
        let entry_name = self.fresh_temp();
        let key_op = EqOperand::Index(Box::new(EqOperand::Name(entry_name.clone())), 0);
        let value_op = EqOperand::Index(Box::new(EqOperand::Name(entry_name.clone())), 1);
        // Primitive keys look the entry up directly (`has` first, so
        // the `get` comparison only runs on a hit); composite keys
        // match any entry whose key and value are both structurally
        // equal.
        let body = if Self::eq_primitive_ty(&key_ty) {
          let has = self.call_expr(
            span,
            self.member_expr(span, self.eq_operand_expr(span, r), "has"),
            vec![self.eq_operand_expr(span, &key_op)],
          );
          let value_eq = self.eq_expr(
            span,
            &value_ty,
            &value_op,
            &EqOperand::Call(
              Box::new(r.clone()),
              "get".to_owned(),
              Box::new(key_op.clone()),
            ),
            depth + 1,
          );
          self.and_all(span, vec![has, value_eq])
        } else {
          let other_name = self.fresh_temp();
          let other_key = EqOperand::Index(Box::new(EqOperand::Name(other_name.clone())), 0);
          let other_value = EqOperand::Index(Box::new(EqOperand::Name(other_name.clone())), 1);
          let key_eq = self.eq_expr(span, &key_ty, &key_op, &other_key, depth + 1);
          let value_eq = self.eq_expr(span, &value_ty, &value_op, &other_value, depth + 1);
          let some_arrow = self.one_param_arrow(
            span,
            &other_name,
            self.and_all(span, vec![key_eq, value_eq]),
          );
          self.call_expr(
            span,
            self.member_expr(span, self.spread_operand_expr(span, r), "some"),
            vec![some_arrow],
          )
        };
        let every_arrow = self.one_param_arrow(span, &entry_name, body);
        let every = self.call_expr(
          span,
          self.member_expr(span, self.spread_operand_expr(span, l), "every"),
          vec![every_arrow],
        );
        self.and_all(span, vec![size_eq, every])
      },
      _ => self.strict_eq_expr(span, l, r),
    }
  }

  fn lower_equality(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    let Expr::Binary { op, left, right } = body.expr(id).clone() else {
      return Expression::new_null_literal(span, &self.builder);
    };
    let negated = op == BinaryOp::NotEqual;
    if Self::is_non_nan_literal(body, left) || Self::is_non_nan_literal(body, right) {
      // ADR-0025: a non-`NaN` literal on either side compares with `===`
      // (for numbers, `0 === -0` is already true).
      let l = self.lower_expr(body, map, left, sink);
      let r = self.lower_expr(body, map, right, sink);
      let operator = if negated {
        BinaryOperator::StrictInequality
      } else {
        BinaryOperator::StrictEquality
      };
      return Expression::new_binary_expression(span, l, operator, r, &self.builder);
    }
    // SameValueZero, inline (ADR-0014): `a === b || (a !== a && b !== b)`.
    // Non-name operands are bound to temporaries first, so nothing is
    // evaluated twice. Prepared operands are just JavaScript names,
    // rebuilt as fresh identifier nodes at each use.
    let mut prepare = |emitter: &mut Self, id: ExprId| -> String {
      if emitter.is_simple_name(body, id) {
        match body.exprs.get(id.index()) {
          Some(Expr::Name(name)) => emitter.lookup(name),
          _ => String::new(),
        }
      } else {
        let temp = emitter.fresh_temp();
        let temp_span = span_of(map.expr_range(id));
        sink.push(emitter.declare_temp(temp_span, &temp));
        emitter.assign_expr_to(id, &temp, body, map, sink);
        temp
      }
    };
    let l = prepare(self, left);
    let r = prepare(self, right);
    // Structural equality (ADR-0009): `#[derive(Eq)]` nominals,
    // and the core composite shapes (`Option`, `Result`, `Array`,
    // tuple, record) always — never bare `===` on heap values.
    // Numbers inside compare SameValueZero via `eq_expr`.
    let structural_ty = [
      self.expr_types.get(&left.0).cloned(),
      self.expr_types.get(&right.0).cloned(),
    ]
    .into_iter()
    .flatten()
    .find(|ty| self.needs_structural_eq(ty));
    if let Some(ty) = structural_ty {
      let equality = self.eq_expr(span, &ty, &EqOperand::Name(l), &EqOperand::Name(r), 0);
      return if negated {
        Expression::new_unary_expression(span, UnaryOperator::LogicalNot, equality, &self.builder)
      } else {
        equality
      };
    }
    let eq = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &l),
      BinaryOperator::StrictEquality,
      self.ident_expr(span, &r),
      &self.builder,
    );
    let l_nan = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &l),
      BinaryOperator::StrictInequality,
      self.ident_expr(span, &l),
      &self.builder,
    );
    let r_nan = Expression::new_binary_expression(
      span,
      self.ident_expr(span, &r),
      BinaryOperator::StrictInequality,
      self.ident_expr(span, &r),
      &self.builder,
    );
    let both_nan =
      Expression::new_logical_expression(span, l_nan, LogicalOperator::And, r_nan, &self.builder);
    let either =
      Expression::new_logical_expression(span, eq, LogicalOperator::Or, both_nan, &self.builder);
    if negated {
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, either, &self.builder)
    } else {
      either
    }
  }

  /// The leaf bindings of a pattern, each with the access path it extracts
  /// from: used to merge an or-pattern's alternatives, whose bindings for
  /// one name may come from different paths.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring emit_pattern_bindings"
  )]
  fn collect_leaf_binds(
    &self,
    body: &Body,
    pattern: PatternId,
    path: &mut Vec<PathSeg>,
    out: &mut Vec<(String, bool, Vec<PathSeg>)>,
    depth: usize,
  ) {
    if depth > 512 {
      return;
    }
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if name != "_" && !self.pattern_is_ctor(pattern) =>
      {
        out.push((name, mutable, path.clone()));
      },
      Pattern::Tuple(elements) =>
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          self.collect_leaf_binds(body, element, path, out, depth + 1);
          path.pop();
        },
      Pattern::Array(elements) => {
        let (pre, post, rest_at) = array_layout(&elements);
        for (index, element) in elements.into_iter().enumerate() {
          match element {
            ArrayPatternElement::Pattern(sub) => {
              if rest_at.is_some() && index > pre {
                path.push(PathSeg::IndexFromEnd(post + pre + 1 - index));
              } else {
                path.push(PathSeg::Index(index));
              }
              self.collect_leaf_binds(body, sub, path, out, depth + 1);
              path.pop();
            },
            ArrayPatternElement::Rest(Some(sub)) => {
              path.push(PathSeg::Slice {
                start: pre,
                trailing: post,
              });
              self.collect_leaf_binds(body, sub, path, out, depth + 1);
              path.pop();
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      Pattern::Or(alternatives) =>
        if let Some(first) = alternatives.first().copied() {
          self.collect_leaf_binds(body, first, path, out, depth + 1);
        },
      Pattern::Record { fields, .. } =>
        for field in fields {
          path.push(PathSeg::Key(field.key));
          self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
          path.pop();
        },
      Pattern::Identifier { .. } =>
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
              path.pop();
            } else {
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        },
      Pattern::PathVariant { fields, .. } => match self.resolved_pattern(pattern).cloned() {
        Some(ResolvedPattern::Constructor(info)) => {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
              path.pop();
            } else {
              self.collect_leaf_binds(body, field.pattern, path, out, depth + 1);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        },
        Some(ResolvedPattern::TypeTest) =>
          if let Some(first) = fields.first() {
            self.collect_leaf_binds(body, first.pattern, path, out, depth + 1);
          },
        _ => {},
      },
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => {},
    }
  }

  /// Emits an or-pattern's bindings: every name is declared once, then
  /// assigned from the alternative that matched (its test decides, in
  /// order), so alternatives extracting one name from different paths
  /// (`Ok(x) | Err(x)`) bind correctly.
  fn emit_or_bindings(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.pattern_range(pattern));
    let Pattern::Or(alternatives) = body.pattern(pattern).clone() else {
      return;
    };
    if let [only] = alternatives.as_slice() {
      self.emit_pattern_bindings(body, map, *only, base_js, path, sink);
      return;
    }
    let mut per_alt: Vec<Vec<(String, bool, Vec<PathSeg>)>> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for alternative in &alternatives {
      let mut binds = Vec::new();
      let mut alt_path = path.clone();
      self.collect_leaf_binds(body, *alternative, &mut alt_path, &mut binds, 0);
      for (name, _, _) in &binds {
        if !names.contains(name) {
          names.push(name.clone());
        }
      }
      per_alt.push(binds);
    }
    for name in &names {
      let js = self.bind_here(name);
      sink.push(self.variable_statement(span, VariableDeclarationKind::Let, &js, None));
      let mut assignments: Vec<(Option<Expression<'a>>, Vec<PathSeg>)> = Vec::new();
      for (alternative, binds) in alternatives.iter().zip(&per_alt) {
        if let Some((_, _, bind_path)) = binds.iter().find(|(bound, _, _)| bound == name) {
          let test = self.pattern_test(body, map, *alternative, base_js, &mut path.clone(), 0);
          assignments.push((test, bind_path.clone()));
        }
      }
      let mut else_sink: Vec<Statement<'a>> = Vec::new();
      for (test, bind_path) in assignments.into_iter().rev() {
        let assign = self.assign_to(span, &js, self.path_expr(span, base_js, &bind_path));
        else_sink = match test {
          Some(test) => vec![Statement::new_if_statement(
            span,
            test,
            self.block_statement(span, vec![assign]),
            (!else_sink.is_empty()).then(|| self.else_statement(span, else_sink)),
            &self.builder,
          )],
          // An always-matching alternative wins over the later ones.
          None => vec![assign],
        };
      }
      sink.extend(else_sink);
    }
  }

  /// Emits the bindings of `pattern` extracted from the subject at
  /// `base_js` (through `path`), in the current scope.
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per pattern form, mirroring collect_leaf_binds"
  )]
  fn emit_pattern_bindings(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.pattern_range(pattern));
    match body.pattern(pattern).clone() {
      Pattern::Bind { name, mutable } | Pattern::Identifier { name, mutable }
        if !self.pattern_is_ctor(pattern) =>
      {
        if name == "_" {
          return;
        }
        let js = self.bind_here(&name);
        let kind = if mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        let value = self.path_expr(span, base_js, path);
        sink.push(self.variable_statement(span, kind, &js, Some(value)));
      },
      Pattern::Tuple(elements) =>
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          self.emit_pattern_bindings(body, map, element, base_js, path, sink);
          path.pop();
        },
      Pattern::Array(elements) => {
        let (pre, post, rest_at) = array_layout(&elements);
        for (index, element) in elements.into_iter().enumerate() {
          match element {
            ArrayPatternElement::Pattern(sub) => {
              if rest_at.is_some() && index > pre {
                path.push(PathSeg::IndexFromEnd(post + pre + 1 - index));
              } else {
                path.push(PathSeg::Index(index));
              }
              self.emit_pattern_bindings(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(Some(sub)) => {
              path.push(PathSeg::Slice {
                start: pre,
                trailing: post,
              });
              self.emit_pattern_bindings(body, map, sub, base_js, path, sink);
              path.pop();
            },
            ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      Pattern::Or(_) => {
        self.emit_or_bindings(body, map, pattern, base_js, path, sink);
      },
      Pattern::Record { fields, .. } =>
        for field in fields {
          path.push(PathSeg::Key(field.key));
          self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
          path.pop();
        },
      Pattern::Identifier { .. } => {
        // A classified bare variant: its fields (none, for a bare
        // name) bind from the subject itself.
        if let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
              path.pop();
            } else {
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        }
      },
      Pattern::PathVariant { fields, .. } => match self.resolved_pattern(pattern).cloned() {
        Some(ResolvedPattern::Constructor(info)) => {
          let seg = self.some_decode_seg(pattern, &info.target);
          if let Some(seg) = seg.clone() {
            path.push(seg);
          }
          for field in info.fields {
            if let Some(key) = &field.key {
              path.push(PathSeg::Key(key.clone()));
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
              path.pop();
            } else {
              self.emit_pattern_bindings(body, map, field.pattern, base_js, path, sink);
            }
          }
          if seg.is_some() {
            path.pop();
          }
        },
        Some(ResolvedPattern::TypeTest) =>
          if let Some(first) = fields.first() {
            self.emit_pattern_bindings(body, map, first.pattern, base_js, path, sink);
          },
        _ => {},
      },
      // `Bind` reaches here only if the guard above failed, which it
      // cannot for a record shorthand (never classified).
      Pattern::Bind { .. }
      | Pattern::Wildcard
      | Pattern::Rest
      | Pattern::Literal(_)
      | Pattern::Range { .. }
      | Pattern::Unsupported { .. } => {},
    }
  }

  fn path_expr(&self, span: Span, base_js: &str, path: &[PathSeg]) -> Expression<'a> {
    let mut expr = self.ident_expr(span, base_js);
    for (position, seg) in path.iter().enumerate() {
      expr = match seg {
        PathSeg::Key(key) if is_valid_ident(key) => {
          let property = IdentifierName::new(span, self.ident(key), &self.builder);
          Expression::new_static_member_expression(span, expr, property, false, &self.builder)
        },
        PathSeg::Key(key) => Expression::new_computed_member_expression(
          span,
          expr,
          Expression::new_string_literal(span, self.alloc(key), None, &self.builder),
          false,
          &self.builder,
        ),
        PathSeg::Index(index) => Expression::new_computed_member_expression(
          span,
          expr,
          self.lower_number(span, &index.to_string()),
          false,
          &self.builder,
        ),
        PathSeg::IndexFromEnd(offset) => {
          let prefix = self.path_expr(span, base_js, &path[.. position]);
          let length = self.length_of(span, prefix);
          let index = Expression::new_binary_expression(
            span,
            length,
            BinaryOperator::Subtraction,
            self.lower_number(span, &offset.to_string()),
            &self.builder,
          );
          Expression::new_computed_member_expression(span, expr, index, false, &self.builder)
        },
        PathSeg::Slice { start, trailing } => {
          let property = IdentifierName::new(span, self.ident("slice"), &self.builder);
          let callee =
            Expression::new_static_member_expression(span, expr, property, false, &self.builder);
          let mut arguments = ArenaVec::new_in(&self.builder);
          arguments.push(Argument::from(self.lower_number(span, &start.to_string())));
          if *trailing > 0 {
            arguments.push(Argument::from(Expression::new_unary_expression(
              span,
              UnaryOperator::UnaryNegation,
              self.lower_number(span, &trailing.to_string()),
              &self.builder,
            )));
          }
          Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
        },
        PathSeg::DecodeOption(payload_ty) => {
          // A decode declared for this subject reads its temporary;
          // anything else (a path outside a pattern walk) rebuilds
          // the decode inline as before.
          let key = Self::decode_key(base_js, &path[..= position]);
          self.decode_temps.get(&key).cloned().map_or_else(
            || {
              let prefix: Vec<PathSeg> = path[.. position].to_vec();
              self.decode_option_expr(span, payload_ty, || self.path_expr(span, base_js, &prefix))
            },
            |temp| self.ident_expr(span, &temp),
          )
        },
      };
    }
    expr
  }

  fn length_of(&self, span: Span, expr: Expression<'a>) -> Expression<'a> {
    let property = IdentifierName::new(span, self.ident("length"), &self.builder);
    Expression::new_static_member_expression(span, expr, property, false, &self.builder)
  }

  /// The checked subject type of `pattern` (from `togi_types`), if
  /// recorded. Type-directed tests read it to drop checks the type
  /// already guarantees; an opaque subject (`Unknown`/`Extern`, a
  /// type parameter, a union, or no recorded type) keeps today's
  /// defensive checks.
  fn pattern_subject_type(&self, pattern: PatternId) -> Option<togi_types::Type> {
    self.pattern_types.get(&pattern.0).cloned()
  }

  /// Whether the checked type of `pattern` is a user-declared
  /// nominal type (a `struct`/enum declaration — not the core
  /// `Option`/`Result`), so its values are known non-null objects or
  /// variant strings and only a tag distinguishes them.
  fn subject_is_nominal(&self, pattern: PatternId) -> bool {
    self
      .pattern_subject_type(pattern)
      .is_some_and(|ty| ty.nominal_decl().is_some_and(|decl| decl.module != "core"))
  }

  /// Whether field paths under `pattern` need no null check: the
  /// checked type is a nominal declaration or a closed record.
  /// (An open record — a parameter annotation such as
  /// `{ name: String }` — still checks, so `let { name } = undefined`
  /// falls through its `else` instead of throwing.)
  fn subject_field_paths_known(&self, pattern: PatternId) -> bool {
    self
      .pattern_subject_type(pattern)
      .is_some_and(|ty| match ty.data() {
        togi_types::TypeData::Record { tail, .. } => {
          matches!(tail, togi_types::RowTail::Closed)
        },
        togi_types::TypeData::Nominal { decl, .. } => decl.module != "core",
        _ => false,
      })
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per constructor kind, type-directed tests"
  )]
  fn variant_pattern_test(
    &mut self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let Some(ResolvedPattern::Constructor(info)) = self.resolved_pattern(pattern).cloned() else {
      return None;
    };
    let info = &info;
    let mut tests: Vec<Expression<'a>> = Vec::new();
    match info.target.kind {
      ConstructorKind::Variant => {
        if info.target.fields.is_empty() {
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictEquality,
            Expression::new_string_literal(
              span,
              self.alloc(&info.target.name),
              None,
              &self.builder,
            ),
            &self.builder,
          ));
        } else {
          // A nominal enum subject is never null and reading its tag
          // is safe for a string variant too: the tag test alone
          // decides. Only an opaque subject keeps ADR-0020's
          // defensive object check (a string variant has typeof
          // 'string', and `null` must fall through, not throw).
          if !self.subject_is_nominal(pattern) {
            tests.push(self.typeof_is(span, self.path_expr(span, base_js, path), "object"));
            tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
          }
          path.push(PathSeg::Key(info.target.tag.clone()));
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictEquality,
            Expression::new_string_literal(
              span,
              self.alloc(&info.target.name),
              None,
              &self.builder,
            ),
            &self.builder,
          ));
          path.pop();
        }
      },
      ConstructorKind::Some => {
        // A known `Option<T>` is `undefined` exactly for `None` (a
        // `Some` of a may-be-empty payload is a marker symbol, never
        // `undefined`); an opaque subject also excludes `null`.
        let is_option = self
          .pattern_subject_type(pattern)
          .is_some_and(|ty| ty.option_inner().is_some());
        if is_option {
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictInequality,
            self.undefined_expr(span),
            &self.builder,
          ));
        } else {
          tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
        }
      },
      ConstructorKind::None => {
        let is_option = self
          .pattern_subject_type(pattern)
          .is_some_and(|ty| ty.option_inner().is_some());
        tests.push(Expression::new_binary_expression(
          span,
          self.path_expr(span, base_js, path),
          if is_option {
            BinaryOperator::StrictEquality
          } else {
            BinaryOperator::Equality
          },
          if is_option {
            self.undefined_expr(span)
          } else {
            Expression::new_null_literal(span, &self.builder)
          },
          &self.builder,
        ));
      },
      ConstructorKind::Ok | ConstructorKind::Err => {
        let want = info.target.kind == ConstructorKind::Ok;
        let is_result = self
          .pattern_subject_type(pattern)
          .is_some_and(|ty| ty.result_args().is_some());
        if is_result {
          // A known `Result` always carries its boolean `ok`.
          path.push(PathSeg::Key("ok".to_owned()));
          let ok_expr = self.path_expr(span, base_js, path);
          tests.push(if want {
            ok_expr
          } else {
            Expression::new_unary_expression(
              span,
              UnaryOperator::LogicalNot,
              ok_expr,
              &self.builder,
            )
          });
        } else {
          tests.push(self.typeof_is(span, self.path_expr(span, base_js, path), "object"));
          tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
          path.push(PathSeg::Key("ok".to_owned()));
          tests.push(Expression::new_binary_expression(
            span,
            self.path_expr(span, base_js, path),
            BinaryOperator::StrictEquality,
            Expression::new_boolean_literal(span, want, &self.builder),
            &self.builder,
          ));
        }
        path.pop();
      },
      ConstructorKind::Struct => {
        let is_newtype = info.target.fields.len() == 1 && info.target.fields[0].is_none();
        // A known nominal struct is a non-null object; only an opaque
        // subject keeps the null check.
        if !is_newtype && !self.subject_is_nominal(pattern) {
          tests.push(self.not_null(span, self.path_expr(span, base_js, path)));
        }
      },
    }
    let seg = self.some_decode_seg(pattern, &info.target);
    if let Some(seg) = seg.clone() {
      path.push(seg);
    }
    for field in &info.fields {
      let pushed = field.key.is_some();
      if let Some(key) = &field.key {
        path.push(PathSeg::Key(key.clone()));
      }
      if let Some(test) = self.pattern_test(body, map, field.pattern, base_js, path, depth + 1) {
        tests.push(test);
      }
      if pushed {
        path.pop();
      }
    }
    if seg.is_some() {
      path.pop();
    }
    tests.into_iter().reduce(|acc, test| {
      Expression::new_logical_expression(span, acc, LogicalOperator::And, test, &self.builder)
    })
  }

  /// The test for a path pattern, by its resolution classification:
  /// a constructor test, a type test (ADR-0019), or a numeric-constant
  /// test (ADR-0025).
  fn path_pattern_test(
    &mut self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let (segments, fields) = match body.pattern(pattern) {
      Pattern::PathVariant {
        segments, fields, ..
      } => (segments.clone(), fields.clone()),
      _ => return None,
    };
    let segments = &segments;
    let fields = &fields;
    match self.resolved_pattern(pattern).cloned() {
      Some(ResolvedPattern::Constructor(_)) =>
        self.variant_pattern_test(pattern, body, map, base_js, path, depth),
      Some(ResolvedPattern::TypeTest) => {
        let type_name = segments.first().cloned().unwrap_or_default();
        let mut test =
          self.type_test_expr(span, || self.path_expr(span, base_js, path), &type_name);
        if let Some(first) = fields.first()
          && let Some(inner) = self.pattern_test(body, map, first.pattern, base_js, path, depth + 1)
        {
          test = Expression::new_logical_expression(
            span,
            test,
            LogicalOperator::And,
            inner,
            &self.builder,
          );
        }
        Some(test)
      },
      Some(ResolvedPattern::NumberConstant(constant)) => {
        let left = self.path_expr(span, base_js, path);
        let right = match constant {
          // ADR-0025: `Number::NaN` matches by SameValueZero, which for
          // NaN is `x !== x`.
          NumberConstant::NaN => self.path_expr(span, base_js, path),
          NumberConstant::Infinity => self.ident_expr(span, "Infinity"),
        };
        let operator = match constant {
          NumberConstant::NaN => BinaryOperator::StrictInequality,
          NumberConstant::Infinity => BinaryOperator::StrictEquality,
        };
        Some(Expression::new_binary_expression(
          span,
          left,
          operator,
          right,
          &self.builder,
        ))
      },
      None => None,
    }
  }

  /// The match test for a pattern against the subject at `base_js`
  /// (through `path`), or `None` when the pattern always matches.
  /// Tuple/record patterns also require a non-null subject so that
  /// `if let { … } = undefined` falls through instead of throwing.
  fn pattern_test(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    pattern: PatternId,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    if depth > 512 {
      return None;
    }
    let span = span_of(map.pattern_range(pattern));
    match body.pattern(pattern).clone() {
      Pattern::Literal(literal) => {
        let left = self.path_expr(span, base_js, path);
        let right = self.literal_expr(span, &literal);
        Some(Expression::new_binary_expression(
          span,
          left,
          BinaryOperator::StrictEquality,
          right,
          &self.builder,
        ))
      },
      Pattern::Tuple(elements) => {
        let mut acc = self.not_null(span, self.path_expr(span, base_js, path));
        for (index, element) in elements.into_iter().enumerate() {
          path.push(PathSeg::Index(index));
          if let Some(test) = self.pattern_test(body, map, element, base_js, path, depth + 1) {
            acc = Expression::new_logical_expression(
              span,
              acc,
              LogicalOperator::And,
              test,
              &self.builder,
            );
          }
          path.pop();
        }
        Some(acc)
      },
      Pattern::Array(_) => self.array_pattern_test(pattern, body, map, base_js, path, depth),
      Pattern::Or(_) => self.or_pattern_test(pattern, body, map, base_js, path, depth),
      Pattern::Range { .. } => self.range_pattern_test(pattern, body, map, base_js, path),
      Pattern::Record { fields, .. } => {
        // A nominal/closed-record subject needs no null check on its
        // field paths; an opaque or open-record subject keeps it, so
        // a missing value falls through instead of throwing.
        let mut acc = (!self.subject_field_paths_known(pattern))
          .then(|| self.not_null(span, self.path_expr(span, base_js, path)));
        for field in fields {
          path.push(PathSeg::Key(field.key));
          if let Some(test) = self.pattern_test(body, map, field.pattern, base_js, path, depth + 1)
          {
            acc = Some(match acc {
              None => test,
              Some(previous) => Expression::new_logical_expression(
                span,
                previous,
                LogicalOperator::And,
                test,
                &self.builder,
              ),
            });
          }
          path.pop();
        }
        acc
      },
      Pattern::Identifier { .. } =>
        if self.pattern_is_ctor(pattern) {
          self.variant_pattern_test(pattern, body, map, base_js, path, depth)
        } else {
          None
        },
      Pattern::PathVariant { .. } =>
        self.path_pattern_test(pattern, body, map, base_js, path, depth),
      Pattern::Bind { .. } | Pattern::Wildcard | Pattern::Rest | Pattern::Unsupported { .. } =>
        None,
    }
  }

  /// The test for an array pattern: `Array.isArray`, a length check (`===`
  /// the element count without a rest, `>=` the fixed count with one), then
  /// each element's test at its index (from the end after a rest, or in the
  /// rest's slice).
  fn array_pattern_test(
    &mut self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &mut Vec<PathSeg>,
    depth: usize,
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let Pattern::Array(elements) = body.pattern(pattern).clone() else {
      return None;
    };
    let path_ref: &[PathSeg] = path;
    let mut acc = self.type_test_expr(span, || self.path_expr(span, base_js, path_ref), "Array");
    let (pre, post, rest_at) = array_layout(&elements);
    let length = self.length_of(span, self.path_expr(span, base_js, path));
    let (operator, bound) = if rest_at.is_some() {
      (BinaryOperator::GreaterEqualThan, pre + post)
    } else {
      (BinaryOperator::StrictEquality, elements.len())
    };
    acc = Expression::new_logical_expression(
      span,
      acc,
      LogicalOperator::And,
      Expression::new_binary_expression(
        span,
        length,
        operator,
        self.lower_number(span, &bound.to_string()),
        &self.builder,
      ),
      &self.builder,
    );
    for (index, element) in elements.into_iter().enumerate() {
      match element {
        ArrayPatternElement::Pattern(sub) => {
          if rest_at.is_some() && index > pre {
            path.push(PathSeg::IndexFromEnd(post + pre + 1 - index));
          } else {
            path.push(PathSeg::Index(index));
          }
          if let Some(test) = self.pattern_test(body, map, sub, base_js, path, depth + 1) {
            acc = Expression::new_logical_expression(
              span,
              acc,
              LogicalOperator::And,
              test,
              &self.builder,
            );
          }
          path.pop();
        },
        ArrayPatternElement::Rest(Some(sub)) => {
          path.push(PathSeg::Slice {
            start: pre,
            trailing: post,
          });
          if let Some(test) = self.pattern_test(body, map, sub, base_js, path, depth + 1) {
            acc = Expression::new_logical_expression(
              span,
              acc,
              LogicalOperator::And,
              test,
              &self.builder,
            );
          }
          path.pop();
        },
        ArrayPatternElement::Rest(None) => {},
      }
    }
    Some(acc)
  }

  /// The test for an or-pattern: the alternatives' tests joined with `||`;
  /// an always-matching alternative makes the whole pattern always match.
  fn or_pattern_test(
    &mut self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &[PathSeg],
    depth: usize,
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let Pattern::Or(alternatives) = body.pattern(pattern).clone() else {
      return None;
    };
    let mut acc: Option<Expression<'a>> = None;
    for alternative in alternatives {
      let test = self.pattern_test(
        body,
        map,
        alternative,
        base_js,
        &mut path.to_vec(),
        depth + 1,
      )?;
      acc = Some(match acc {
        None => test,
        Some(previous) => Expression::new_logical_expression(
          span,
          previous,
          LogicalOperator::Or,
          test,
          &self.builder,
        ),
      });
    }
    acc
  }

  /// The test for a literal range pattern: `start <= subject` and
  /// `subject < end` (or `<= end` for `..=`).
  fn range_pattern_test(
    &self,
    pattern: PatternId,
    body: &Body,
    map: &BodySourceMap,
    base_js: &str,
    path: &[PathSeg],
  ) -> Option<Expression<'a>> {
    let span = span_of(map.pattern_range(pattern));
    let Pattern::Range {
      start,
      end,
      inclusive,
    } = body.pattern(pattern).clone()
    else {
      return None;
    };
    let subject = || self.path_expr(span, base_js, path);
    let mut tests: Vec<Expression<'a>> = Vec::new();
    if let Some(from) = self.range_endpoint_expr(body, span, start) {
      tests.push(Expression::new_binary_expression(
        span,
        subject(),
        BinaryOperator::GreaterEqualThan,
        from,
        &self.builder,
      ));
    }
    if let Some(to) = self.range_endpoint_expr(body, span, end) {
      tests.push(Expression::new_binary_expression(
        span,
        subject(),
        if inclusive {
          BinaryOperator::LessEqualThan
        } else {
          BinaryOperator::LessThan
        },
        to,
        &self.builder,
      ));
    }
    tests.into_iter().reduce(|acc, test| {
      Expression::new_logical_expression(span, acc, LogicalOperator::And, test, &self.builder)
    })
  }

  /// A range pattern's endpoint as a comparison value: literal endpoints
  /// (the parser requires them) become their literals.
  fn range_endpoint_expr(
    &self,
    body: &Body,
    span: Span,
    pattern: PatternId,
  ) -> Option<Expression<'a>> {
    match body.pattern(pattern) {
      Pattern::Literal(literal) => Some(self.literal_expr(span, literal)),
      _ => None,
    }
  }

  fn typeof_is(&self, span: Span, expr: Expression<'a>, expected: &str) -> Expression<'a> {
    let typeof_expr =
      Expression::new_unary_expression(span, UnaryOperator::Typeof, expr, &self.builder);
    Expression::new_binary_expression(
      span,
      typeof_expr,
      BinaryOperator::StrictEquality,
      Expression::new_string_literal(span, self.alloc(expected), None, &self.builder),
      &self.builder,
    )
  }

  /// The runtime test for a type-test pattern (ADR-0019): `typeof` for
  /// the primitive type names, `Array.isArray` for `Array`, and
  /// `instanceof` for everything else (classes such as `Buffer`).
  fn type_test_expr(
    &self,
    span: Span,
    mut subject: impl FnMut() -> Expression<'a>,
    type_name: &str,
  ) -> Expression<'a> {
    match type_name {
      "String" => self.typeof_is(span, subject(), "string"),
      "Number" => self.typeof_is(span, subject(), "number"),
      "Bool" | "Boolean" => self.typeof_is(span, subject(), "boolean"),
      "BigInt" => self.typeof_is(span, subject(), "bigint"),
      "Symbol" => self.typeof_is(span, subject(), "symbol"),
      "Function" => self.typeof_is(span, subject(), "function"),
      "Object" => {
        let object = self.typeof_is(span, subject(), "object");
        let not_null = self.not_null(span, subject());
        Expression::new_logical_expression(
          span,
          object,
          LogicalOperator::And,
          not_null,
          &self.builder,
        )
      },
      "Array" => {
        let array = self.ident_expr(span, "Array");
        let property = IdentifierName::new(span, self.ident("isArray"), &self.builder);
        let callee =
          Expression::new_static_member_expression(span, array, property, false, &self.builder);
        let mut arguments = ArenaVec::new_in(&self.builder);
        arguments.push(Argument::from(subject()));
        Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
      },
      _ => {
        let js = self.lookup(type_name);
        Expression::new_binary_expression(
          span,
          subject(),
          BinaryOperator::Instanceof,
          self.ident_expr(span, &js),
          &self.builder,
        )
      },
    }
  }

  fn not_null(&self, span: Span, expr: Expression<'a>) -> Expression<'a> {
    Expression::new_binary_expression(
      span,
      expr,
      BinaryOperator::Inequality,
      Expression::new_null_literal(span, &self.builder),
      &self.builder,
    )
  }

  fn literal_expr(&self, span: Span, literal: &LiteralPattern) -> Expression<'a> {
    match literal {
      LiteralPattern::String(value) =>
        Expression::new_string_literal(span, self.alloc(value), None, &self.builder),
      LiteralPattern::Bool(value) => Expression::new_boolean_literal(span, *value, &self.builder),
      LiteralPattern::Number(raw) => raw.strip_prefix('-').map_or_else(
        || self.lower_number(span, raw),
        |rest| {
          Expression::new_unary_expression(
            span,
            UnaryOperator::UnaryNegation,
            self.lower_number(span, rest),
            &self.builder,
          )
        },
      ),
    }
  }

  fn assignment_target(&self, span: Span, lowered: Expression<'a>) -> AssignmentTarget<'a> {
    match lowered {
      Expression::Identifier(reference) => AssignmentTarget::from(
        SimpleAssignmentTarget::AssignmentTargetIdentifier(reference),
      ),
      Expression::StaticMemberExpression(member) => AssignmentTarget::from(
        SimpleAssignmentTarget::from(MemberExpression::StaticMemberExpression(member)),
      ),
      Expression::ComputedMemberExpression(member) => AssignmentTarget::from(
        SimpleAssignmentTarget::from(MemberExpression::ComputedMemberExpression(member)),
      ),
      // Member/index targets lower to member expressions above; anything
      // else is unreachable while emission runs.
      _ => self.placeholder_target(span),
    }
  }

  fn placeholder_target(&self, span: Span) -> AssignmentTarget<'a> {
    let reference = IdentifierReference::boxed(span, self.ident("_"), &self.builder);
    AssignmentTarget::from(SimpleAssignmentTarget::AssignmentTargetIdentifier(
      reference,
    ))
  }

  /// Emits a local `fn` (ticket 04) as a nested JS `function`
  /// declaration — hoisting comes from JavaScript. The name was
  /// pre-bound by `pre_bind_local_fns`, so recursive and sibling
  /// references inside the body resolve through the outer scope.
  fn emit_local_fn(
    &mut self,
    name: &str,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let span = span_of(map.expr_range(id));
    let Expr::Closure {
      params,
      body: closure_body,
      ..
    } = body.expr(id).clone()
    else {
      return;
    };
    let js_name = self.lookup(name);
    let ranges = map
      .closure_param_ranges
      .get(id.index())
      .map_or(&[][..], Vec::as_slice);
    // Like an arrow: capture the evidence in scope when there is
    // one, otherwise take the trailing `$h` parameter (ADR-0007).
    let needs_evidence = self.expr_needs_evidence(id);
    let evidence_param =
      (needs_evidence && self.evidence.is_none()).then(|| self.evidence_name_after(None));
    self.push_scope();
    let block_statements: &[HirStatement] = match body.expr(closure_body) {
      Expr::Block { statements, .. } => statements,
      _ => &[],
    };
    let (formal, skip) = self.bind_and_formal_params(
      &params,
      ranges,
      span,
      body,
      block_statements,
      evidence_param.as_deref(),
    );
    let saved_evidence = self.evidence.clone();
    if let Some(evidence) = &evidence_param {
      self.evidence = Some(evidence.clone());
    }
    // A local `fn` performing `ctl` emits as a generator (ADR-0016).
    let is_gen = self.expr_performs_ctl(id);
    let tco_ctx = if expr_contains_await(body, closure_body, 0) || is_gen {
      None
    } else {
      let param_js: Vec<String> = params
        .iter()
        .map(|param| self.lookup(&param.name))
        .collect();
      let candidate = TcoCtx {
        source_name: Some(name.to_owned()),
        js_name: js_name.clone(),
        param_js,
      };
      let (plan_statements, plan_tail): (&[HirStatement], Option<ExprId>) =
        match body.expr(closure_body) {
          Expr::Block { statements, tail } => (statements, *tail),
          _ => (&[], Some(closure_body)),
        };
      self.plan_tail_call(&candidate, body, &params, plan_statements, plan_tail)
    };
    let saved_tco = self.tco.clone();
    self.tco.clone_from(&tco_ctx);
    let saved_ensures = std::mem::take(&mut self.ensures);
    let saved_gen = self.in_gen;
    self.in_gen = is_gen;
    let mut inner = Vec::new();
    if let Expr::Block { statements, tail } = body.expr(closure_body).clone() {
      self.emit_body_contents(body, map, &statements, tail, &skip, &mut inner);
    } else if self.is_never_statement_expr(body, closure_body) {
      self.lower_expr_statement_into(closure_body, body, map, &mut inner);
    } else {
      // A flattening body (`match`, a non-ternary `if`, …) returns
      // from each branch instead of assigning a temporary first.
      self.emit_value_to(closure_body, ValueTarget::Return, body, map, &mut inner);
    }
    self.in_gen = saved_gen;
    self.evidence = saved_evidence;
    self.tco = saved_tco;
    self.ensures = saved_ensures;
    self.pop_scope();
    let inner = if tco_ctx.is_some() {
      vec![self.wrap_tco_loop(span, inner)]
    } else {
      inner
    };
    let function_body = self.function_body_boxed(span, inner);
    let binding = oxc_ast::ast::BindingIdentifier::new(span, self.ident(&js_name), &self.builder);
    let declaration = Declaration::new_function_declaration(
      span,
      FunctionType::FunctionDeclaration,
      Some(binding),
      is_gen,
      expr_contains_await(body, closure_body, 0),
      false,
      None,
      None,
      formal,
      None,
      Some(function_body),
      &self.builder,
    );
    sink.push(Statement::from(declaration));
  }

  /// A closure over `params`/`closure_body`: the shared arrow
  /// lowering for arrows and handler clauses. `evidence_param`, when
  /// given, is the trailing `$h` parameter and the evidence in
  /// scope inside the body; otherwise the enclosing evidence (if
  /// any) is captured lexically.
  #[allow(
    clippy::too_many_arguments,
    reason = "the arrow parts bundled like the other lowering helpers"
  )]
  fn lower_arrow(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    span: Span,
    params: &[Param],
    closure_body: ExprId,
    ranges: &[TextRange],
    evidence_param: Option<&str>,
    is_gen: bool,
  ) -> Expression<'a> {
    self.push_scope();
    let block_statements: &[HirStatement] = match body.expr(closure_body) {
      Expr::Block { statements, .. } => statements,
      _ => &[],
    };
    let (formal, skip) =
      self.bind_and_formal_params(params, ranges, span, body, block_statements, evidence_param);
    let saved_evidence = self.evidence.clone();
    if let Some(evidence) = evidence_param {
      self.evidence = Some(evidence.to_owned());
    }
    // A closure is its own function: an enclosing tail-call plan
    // never applies inside it (its parameters are its own).
    let saved_tco = self.tco.take();
    // The enclosing function's `?? undefined` return normalisation
    // (ADR-0015) never applies to a closure's own returns.
    let saved_normalize = std::mem::replace(&mut self.normalize_option_return, false);
    // A closure's own returns are not the enclosing function's
    // returns, so its `#[ensures(...)]` checks do not apply inside.
    let saved_ensures = std::mem::take(&mut self.ensures);
    // A closure performing `ctl` is a generator function (ADR-0016);
    // a plain arrow (handler clauses included) is not.
    let saved_gen = self.in_gen;
    self.in_gen = is_gen;
    let mut inner = Vec::new();
    let arrow_body = if let Expr::Block { statements, tail } = body.expr(closure_body).clone() {
      self.emit_body_contents(body, map, &statements, tail, &skip, &mut inner);
      ArrowFunctionBody::FunctionBody(
        self.function_body_boxed(span_of(map.expr_range(closure_body)), inner),
      )
    } else if self.is_never_statement_expr(body, closure_body) {
      // `x => return x` / `() => panic(…)`: the body is a statement;
      // there is no returned value after it.
      self.lower_expr_statement_into(closure_body, body, map, &mut inner);
      ArrowFunctionBody::FunctionBody(
        self.function_body_boxed(span_of(map.expr_range(closure_body)), inner),
      )
    } else if matches!(
      body.expr(closure_body),
      Expr::Match { .. } | Expr::Unsafe(_)
    ) || (matches!(body.expr(closure_body), Expr::If { .. })
      && self.ternary_parts(body, closure_body).is_none())
    {
      // A flattening body returns from each branch (tail position).
      self.emit_value_to(closure_body, ValueTarget::Return, body, map, &mut inner);
      ArrowFunctionBody::FunctionBody(
        self.function_body_boxed(span_of(map.expr_range(closure_body)), inner),
      )
    } else {
      let value = self.lower_expr(body, map, closure_body, &mut inner);
      if inner.is_empty() && !is_gen {
        ArrowFunctionBody::from(value)
      } else {
        let return_span = span_of(map.expr_range(closure_body));
        inner.push(Statement::new_return_statement(
          return_span,
          Some(value),
          &self.builder,
        ));
        ArrowFunctionBody::FunctionBody(self.function_body_boxed(return_span, inner))
      }
    };
    self.evidence = saved_evidence;
    self.in_gen = saved_gen;
    self.tco = saved_tco;
    self.normalize_option_return = saved_normalize;
    self.ensures = saved_ensures;
    self.pop_scope();
    if is_gen {
      // A generator closure: `function* (…) { … }` (an arrow cannot
      // yield, ADR-0016).
      // A generator body never stays an expression body above (the
      // empty-`inner` case returns explicitly), so only the function
      // body arm occurs.
      let function_body = match arrow_body {
        ArrowFunctionBody::FunctionBody(function_body) => function_body,
        _ => self.function_body_boxed(span, Vec::new()),
      };
      Expression::new_function_expression(
        span,
        FunctionType::FunctionExpression,
        None,
        true,
        expr_contains_await(body, closure_body, 0),
        false,
        None,
        None,
        formal,
        None,
        Some(function_body),
        &self.builder,
      )
    } else {
      Expression::new_arrow_function_expression(
        span,
        expr_contains_await(body, closure_body, 0),
        None,
        formal,
        None,
        arrow_body,
        &self.builder,
      )
    }
  }

  /// An arrow closure (ADR-0008): where its row needs evidence and
  /// an evidence variable is in scope at the definition, it captures
  /// that variable lexically — so a closure handed to JavaScript
  /// (`.map`, a callback) keeps the handlers in scope when it was
  /// created (ADR-0016), and JavaScript's own call arguments never
  /// land in a `$h` parameter. With no evidence in scope it takes
  /// the trailing `$h` parameter instead (ADR-0007).
  fn lower_closure(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    params: &[Param],
    closure_body: ExprId,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    let ranges = map
      .closure_param_ranges
      .get(id.index())
      .map_or(&[][..], Vec::as_slice);
    let evidence_param = (self.expr_needs_evidence(id) && self.evidence.is_none())
      .then(|| self.evidence_name_after(None));
    let is_gen = self.expr_performs_ctl(id);
    self.lower_arrow(
      body,
      map,
      span,
      params,
      closure_body,
      ranges,
      evidence_param.as_deref(),
      is_gen,
    )
  }

  /// A handler clause (`op(params) => body`, or the `return` clause)
  /// as a plain arrow: it always runs with the evidence in scope at
  /// the `handle` (the outer evidence), captured lexically.
  fn lower_clause_arrow(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    span: Span,
    params: &[Param],
    clause_body: ExprId,
    with_resume: bool,
  ) -> Expression<'a> {
    // A `ctl` clause takes the one-shot `resume` as an extra trailing
    // parameter (ADR-0016), bound like a written parameter so the
    // clause body resolves `resume` to it.
    let owned_params;
    let params = if with_resume && !params.iter().any(|param| param.name == "resume") {
      owned_params = {
        let mut owned = params.to_vec();
        owned.push(Param {
          name: "resume".to_owned(),
          mutable: false,
          ty: None,
          pattern: None,
          pattern_text: None,
        });
        owned
      };
      &owned_params
    } else {
      params
    };
    self.lower_arrow(body, map, span, params, clause_body, &[], None, false)
  }

  /// The handlers object a `handle` builds: the outer evidence
  /// spread (when there is one), then one `{ Page: { op: arrow } }`
  /// entry per handled effect, clauses grouped by effect name in
  /// first-appearance order. Clause arrows are lowered with the
  /// outer evidence in scope, so clause bodies run as ordinary
  /// enclosing code (ADR-0007).
  fn handlers_object(
    &mut self,
    span: Span,
    clauses: &[togi_hir::HandlerClause],
    clause_effects: &[(String, String)],
    ctl_effects: &[(String, String)],
    body: &Body,
    map: &BodySourceMap,
  ) -> Expression<'a> {
    let mut properties = ArenaVec::new_in(&self.builder);
    if let Some(evidence) = &self.evidence {
      let spread = self.ident_expr(span, evidence);
      properties.push(ObjectPropertyKind::SpreadProperty(SpreadElement::boxed(
        span,
        spread,
        &self.builder,
      )));
    }
    let mut groups: Vec<(String, Vec<(String, Expression<'a>)>)> = Vec::new();
    let mut effects = clause_effects.iter();
    for clause in clauses {
      let togi_hir::HandlerClause::Operation {
        name,
        params,
        body: clause_body,
      } = clause
      else {
        continue;
      };
      let Some((effect, _)) = effects.next() else {
        continue;
      };
      let with_resume = ctl_effects
        .iter()
        .any(|(ctl_effect, ctl_op)| ctl_effect == effect && ctl_op == name);
      let arrow = self.lower_clause_arrow(body, map, span, params, *clause_body, with_resume);
      let group_index = groups
        .iter()
        .position(|(seen, _)| seen == effect)
        .unwrap_or_else(|| {
          groups.push((effect.clone(), Vec::new()));
          groups.len() - 1
        });
      groups[group_index].1.push((name.clone(), arrow));
    }
    for (effect, operations) in groups {
      let mut op_properties = ArenaVec::new_in(&self.builder);
      for (operation, arrow) in operations {
        op_properties.push(self.field_property(span, &operation, arrow));
      }
      let object = Expression::new_object_expression(span, op_properties, &self.builder);
      properties.push(self.field_property(span, &effect, object));
    }
    Expression::new_object_expression(span, properties, &self.builder)
  }

  /// A `handle` expression lowered for `target` (ADR-0007): a block
  /// declaring the new evidence (`const $h1 = { ...$h, Log: { … } }`,
  /// or just the new object with no outer evidence), the handled
  /// expression evaluated inside it with that evidence, then — when
  /// a `return(x) => …` clause is written — its arrow applied to
  /// the result with the outer evidence restored. Without a return
  /// clause the handled value goes straight to the target, in tail
  /// position returning from inside the block.
  fn lower_handle_to(
    &mut self,
    parts: HandleParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let HandleParts {
      id,
      expr,
      clauses,
      target,
    } = parts;
    let span = span_of(map.expr_range(id));
    // A tail self-call inside the handled expression runs with the
    // handlers installed here, not the function's own evidence, so
    // it is never loop-carried: clear the plan for the whole
    // `handle` (clause arrows clear it again themselves).
    let saved_tco = self.tco.take();
    let outer_evidence = self.evidence.clone();
    let clause_effects = self.handle_effects.get(&id.0).cloned().unwrap_or_default();
    let return_clause = clauses.iter().find_map(|clause| match clause {
      togi_hir::HandlerClause::Return { params, body } => Some((params.clone(), *body)),
      togi_hir::HandlerClause::Operation { .. } => None,
    });
    let ctl_effects = self
      .ctl_handle_effects
      .get(&id.0)
      .cloned()
      .unwrap_or_default();
    if !ctl_effects.is_empty() {
      self.lower_handle_ctl_to(
        HandleParts {
          id,
          expr,
          clauses,
          target,
        },
        body,
        map,
        sink,
        &clause_effects,
        &ctl_effects,
        return_clause.as_ref(),
      );
      self.tco = saved_tco;
      return;
    }
    // Built first, with the outer evidence in scope: the clause
    // arrows capture it lexically from the enclosing scope.
    let object = self.handlers_object(span, clauses, &clause_effects, &ctl_effects, body, map);
    let new_evidence = self.evidence_name_after(outer_evidence.as_deref());
    let mut block: Vec<Statement<'a>> = vec![self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &new_evidence,
      Some(object),
    )];
    let temp = return_clause.as_ref().map(|_| self.fresh_temp());
    self.push_scope();
    if let Some(scope) = self.scopes.last_mut() {
      scope.js_names.insert(new_evidence.clone());
    }
    let saved_evidence = self.evidence.clone();
    self.evidence = Some(new_evidence);
    if let Some(temp) = &temp {
      self.assign_expr_to(expr, temp, body, map, &mut block);
    } else {
      match target {
        ValueTarget::Assign(name) => {
          let name = name.clone();
          self.assign_expr_to(expr, &name, body, map, &mut block);
        },
        ValueTarget::Return => {
          self.emit_value_to(expr, ValueTarget::Return, body, map, &mut block);
        },
        ValueTarget::Discard => {
          self.lower_expr_statement_into(expr, body, map, &mut block);
        },
      }
    }
    self.evidence = saved_evidence;
    self.pop_scope();
    // The return-clause temporary is declared outside the block:
    // the clause arrow is applied after the block ends.
    if let Some(temp) = &temp {
      sink.push(self.declare_temp(span, temp));
    }
    sink.push(self.block_statement(span, block));
    if let (Some((params, clause_body)), Some(temp)) = (return_clause, temp) {
      let arrow = self.lower_clause_arrow(body, map, span, &params, clause_body, false);
      let mut arguments = ArenaVec::new_in(&self.builder);
      arguments.push(Argument::from(self.ident_expr(span, &temp)));
      let applied =
        Expression::new_call_expression(span, arrow, None, arguments, false, &self.builder);
      match target {
        ValueTarget::Assign(name) => {
          let name = name.clone();
          sink.push(self.assign_to(span, &name, applied));
        },
        ValueTarget::Return => {
          self.emit_return_into(span, Some(applied), body, map, sink);
        },
        ValueTarget::Discard => {
          sink.push(self.expr_statement(span, applied));
        },
      }
    }
    self.tco = saved_tco;
  }

  /// `['Ask', 'Raise']`: the effect names a `ctl` trampoline handles
  /// (built fresh per loop, ADR-0016).
  fn ctl_handled_array(&self, span: Span, names: &[String]) -> Expression<'a> {
    let mut elements = ArenaVec::new_in(&self.builder);
    for name in names {
      elements.push(ArrayExpressionElement::from(
        Expression::new_string_literal(span, self.alloc(name), None, &self.builder),
      ));
    }
    Expression::new_array_expression(span, elements, &self.builder)
  }

  /// `throw new Error('unhandled effect ' + req.effect + '::' + req.op)`.
  fn ctl_unhandled_throw(&self, span: Span, req: &str) -> Statement<'a> {
    let effect = self.member_expr(span, self.ident_expr(span, req), "effect");
    let message = Expression::new_binary_expression(
      span,
      Expression::new_binary_expression(
        span,
        Expression::new_string_literal(span, self.alloc("unhandled effect "), None, &self.builder),
        BinaryOperator::Addition,
        effect,
        &self.builder,
      ),
      BinaryOperator::Addition,
      Expression::new_binary_expression(
        span,
        Expression::new_string_literal(span, self.alloc("::"), None, &self.builder),
        BinaryOperator::Addition,
        self.member_expr(span, self.ident_expr(span, req), "op"),
        &self.builder,
      ),
      &self.builder,
    );
    self.throw_statement(span, NeverKind::Panic, Some(message))
  }

  /// The one-shot `resume` arrow a trampoline clause call receives:
  /// `(val) => { if (used || !live) throw new Error('togi: resume
  /// called more than once'); used = true; return $drive(val); }`.
  fn ctl_resume_arrow(
    &self,
    span: Span,
    drive: &str,
    used: &str,
    live: &str,
    val: &str,
  ) -> Expression<'a> {
    let condition = Expression::new_logical_expression(
      span,
      self.ident_expr(span, used),
      LogicalOperator::Or,
      Expression::new_unary_expression(
        span,
        UnaryOperator::LogicalNot,
        self.ident_expr(span, live),
        &self.builder,
      ),
      &self.builder,
    );
    let body = vec![
      Statement::new_if_statement(
        span,
        condition,
        self.block_statement(span, vec![self.throw_statement(
          span,
          NeverKind::Panic,
          Some(Expression::new_string_literal(
            span,
            self.alloc("togi: resume called more than once"),
            None,
            &self.builder,
          )),
        )]),
        None,
        &self.builder,
      ),
      self.assign_to(
        span,
        used,
        Expression::new_boolean_literal(span, true, &self.builder),
      ),
      Statement::new_return_statement(
        span,
        Some(self.call_expr(span, self.ident_expr(span, drive), vec![
          self.ident_expr(span, val),
        ])),
        &self.builder,
      ),
    ];
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      self.formal_params(&[val.to_owned()], &[], span),
      None,
      ArrowFunctionBody::FunctionBody(self.function_body_boxed(span, body)),
      &self.builder,
    )
  }

  /// `$gen.next(arg?)` for a trampoline generator variable.
  fn ctl_next_call(
    &self,
    span: Span,
    gen_var: &str,
    arg: Option<Expression<'a>>,
  ) -> Expression<'a> {
    let next = self.member_expr(span, self.ident_expr(span, gen_var), "next");
    self.call_expr(span, next, arg.into_iter().collect())
  }

  /// A `handle` with `ctl` clauses lowered for `target` (ADR-0016):
  /// the handled expression runs inside a local generator function,
  /// and a local trampoline in the enclosing block drives it.
  /// `resume(val)` re-enters the trampoline (the `$drive` arrow) and
  /// returns the final result; a clause that returns without calling
  /// it aborts the `handle` with its own value. A request for an
  /// effect this handle does not handle is re-yielded to the
  /// enclosing generator when there is one, and throws otherwise.
  #[allow(
    clippy::too_many_lines,
    reason = "the trampoline block is built in one pass like lower_handle_to"
  )]
  #[allow(
    clippy::too_many_arguments,
    reason = "the handle parts bundled like the other lowering helpers"
  )]
  fn lower_handle_ctl_to(
    &mut self,
    parts: HandleParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
    clause_effects: &[(String, String)],
    ctl_effects: &[(String, String)],
    return_clause: Option<&(Vec<Param>, ExprId)>,
  ) {
    let HandleParts {
      id,
      expr,
      clauses,
      target,
    } = parts;
    let span = span_of(map.expr_range(id));
    let outer_evidence = self.evidence.clone();
    let outer_gen = self.in_gen;
    let mut handled_names: Vec<String> = Vec::new();
    for (effect, _) in ctl_effects {
      if !handled_names.contains(effect) {
        handled_names.push(effect.clone());
      }
    }
    // Built first, with the outer evidence in scope: the clause
    // arrows (with `resume` on the `ctl` ones) and the `return`
    // clause arrow capture it lexically.
    let object = self.handlers_object(span, clauses, clause_effects, ctl_effects, body, map);
    let return_arrow = return_clause.map(|(params, clause_body)| {
      self.lower_clause_arrow(body, map, span, params, *clause_body, false)
    });
    let new_evidence = self.evidence_name_after(outer_evidence.as_deref());
    // The handled expression as a generator function: `ctl`
    // operations yield their requests and calls to `ctl`-performing
    // functions delegate, while its `fn` operations use the new
    // evidence captured lexically from the trampoline block.
    let wrapper_temp = self.fresh_temp();
    let mut wrapper_body: Vec<Statement<'a>> = Vec::new();
    wrapper_body.push(self.declare_temp(span, &wrapper_temp));
    let saved_evidence = self.evidence.clone();
    self.evidence = Some(new_evidence.clone());
    self.in_gen = true;
    self.push_scope();
    if let Some(scope) = self.scopes.last_mut() {
      scope.js_names.insert(new_evidence.clone());
    }
    self.assign_expr_to(expr, &wrapper_temp, body, map, &mut wrapper_body);
    self.pop_scope();
    self.in_gen = outer_gen;
    self.evidence = saved_evidence;
    wrapper_body.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, &wrapper_temp)),
      &self.builder,
    ));
    let wrapper_fn = Expression::new_function_expression(
      span,
      FunctionType::FunctionExpression,
      None,
      true,
      false,
      false,
      None,
      None,
      self.formal_params(&[], &[], span),
      None,
      Some(self.function_body_boxed(span, wrapper_body)),
      &self.builder,
    );
    // Trampoline locals (fresh per handle, so nested handles and the
    // two driving loops never share a binding).
    let gen_var = self.fresh_temp();
    let result_var = self.fresh_temp();
    let drive_var = self.fresh_temp();
    let ret_var = self.fresh_temp();
    let has_return = return_arrow.is_some();
    // `$hN[req.effect][req.op]` for a request variable.
    let handler_lookup = |emitter: &Self, req: &str| -> Expression<'a> {
      let by_effect = Expression::new_computed_member_expression(
        span,
        emitter.ident_expr(span, &new_evidence),
        emitter.member_expr(span, emitter.ident_expr(span, req), "effect"),
        false,
        &emitter.builder,
      );
      Expression::new_computed_member_expression(
        span,
        by_effect,
        emitter.member_expr(span, emitter.ident_expr(span, req), "op"),
        false,
        &emitter.builder,
      )
    };
    // `handler(...req.args, resume)` for a request variable.
    let handler_call = |emitter: &Self, handler: &str, req: &str, resume: &str| -> Expression<'a> {
      let mut arguments = ArenaVec::new_in(&emitter.builder);
      arguments.push(Argument::new_spread_element(
        span,
        emitter.member_expr(span, emitter.ident_expr(span, req), "args"),
        &emitter.builder,
      ));
      arguments.push(Argument::from(emitter.ident_expr(span, resume)));
      Expression::new_call_expression(
        span,
        emitter.ident_expr(span, handler),
        None,
        arguments,
        false,
        &emitter.builder,
      )
    };
    // `<return clause arrow>(value)`, or the value itself.
    let applied = |emitter: &Self, value: Expression<'a>| -> Expression<'a> {
      if has_return {
        emitter.call_expr(span, emitter.ident_expr(span, &ret_var), vec![value])
      } else {
        value
      }
    };
    // `['Ask', …].includes(req.effect)` for a request variable.
    let handled_check = |emitter: &Self, req: &str| -> Expression<'a> {
      emitter.call_expr(
        span,
        emitter.member_expr(
          span,
          emitter.ctl_handled_array(span, &handled_names),
          "includes",
        ),
        vec![emitter.member_expr(span, emitter.ident_expr(span, req), "effect")],
      )
    };
    let bool_literal =
      |emitter: &Self, value: bool| Expression::new_boolean_literal(span, value, &emitter.builder);
    let negated = |emitter: &Self, value: Expression<'a>| {
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, value, &emitter.builder)
    };
    // The `$drive` arrow: `resume` re-enters here. It drives the
    // generator until it completes (applying any `return` clause) or
    // a handled clause returns the final result (resuming through a
    // nested `$drive`, or aborting without resuming).
    let drive_step = self.fresh_temp();
    let drive_req = self.fresh_temp();
    let drive_handler = self.fresh_temp();
    let drive_used = self.fresh_temp();
    let drive_live = self.fresh_temp();
    let drive_param = self.fresh_temp();
    let drive_resume = self.fresh_temp();
    let drive_resume_param = self.fresh_temp();
    let drive_out = self.fresh_temp();
    let mut drive_loop: Vec<Statement<'a>> = Vec::new();
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_req,
      Some(self.member_expr(span, self.ident_expr(span, &drive_step), "value")),
    ));
    drive_loop.push(Statement::new_if_statement(
      span,
      negated(self, handled_check(self, &drive_req)),
      // Throw a `{ forward: req }` sentinel: the inline drive in the
      // enclosing block catches it, re-yields the request when an
      // enclosing generator is in scope, and re-drives with the reply.
      self.block_statement(span, vec![Statement::new_throw_statement(
        span,
        {
          let mut properties = ArenaVec::new_in(&self.builder);
          properties.push(self.field_property(span, "forward", self.ident_expr(span, &drive_req)));
          Expression::new_object_expression(span, properties, &self.builder)
        },
        &self.builder,
      )]),
      None,
      &self.builder,
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_handler,
      Some(handler_lookup(self, &drive_req)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &drive_used,
      Some(bool_literal(self, false)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &drive_live,
      Some(bool_literal(self, true)),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_resume,
      Some(self.ctl_resume_arrow(
        span,
        &drive_var,
        &drive_used,
        &drive_live,
        &drive_resume_param,
      )),
    ));
    drive_loop.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_out,
      Some(handler_call(
        self,
        &drive_handler,
        &drive_req,
        &drive_resume,
      )),
    ));
    drive_loop.push(self.assign_to(span, &drive_live, bool_literal(self, false)));
    drive_loop.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, &drive_out)),
      &self.builder,
    ));
    let drive_body: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &drive_step,
        Some(self.ctl_next_call(span, &gen_var, Some(self.ident_expr(span, &drive_param)))),
      ),
      Statement::new_while_statement(
        span,
        negated(
          self,
          self.member_expr(span, self.ident_expr(span, &drive_step), "done"),
        ),
        self.block_statement(span, drive_loop),
        &self.builder,
      ),
      Statement::new_return_statement(
        span,
        Some(applied(
          self,
          self.member_expr(span, self.ident_expr(span, &drive_step), "value"),
        )),
        &self.builder,
      ),
    ];
    let drive_arrow = Expression::new_arrow_function_expression(
      span,
      false,
      None,
      self.formal_params(std::slice::from_ref(&drive_param), &[], span),
      None,
      ArrowFunctionBody::FunctionBody(self.function_body_boxed(span, drive_body)),
      &self.builder,
    );
    // The trampoline block: the handlers object, the generator, the
    // `$drive` arrow, then the initial drive inlined in the enclosing
    // flow so a request this handle does not handle can be re-yielded
    // to an enclosing generator.
    let mut block: Vec<Statement<'a>> = Vec::new();
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &new_evidence,
      Some(object),
    ));
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &gen_var,
      Some(self.call_expr(span, wrapper_fn, Vec::new())),
    ));
    if let Some(return_arrow) = return_arrow {
      block.push(self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &ret_var,
        Some(return_arrow),
      ));
    }
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &drive_var,
      Some(drive_arrow),
    ));
    block.push(self.declare_temp(span, &result_var));
    let step_var = self.fresh_temp();
    let step_req = self.fresh_temp();
    let handler_var = self.fresh_temp();
    let used_var = self.fresh_temp();
    let live_var = self.fresh_temp();
    let resume_var = self.fresh_temp();
    let resume_param = self.fresh_temp();
    let fwd_var = self.fresh_temp();
    let settled_var = self.fresh_temp();
    let feed_var = self.fresh_temp();
    let has_feed_var = self.fresh_temp();
    let error_var = self.fresh_temp();
    let bad_var = self.fresh_temp();
    block.push(self.variable_statement(
      span,
      VariableDeclarationKind::Let,
      &step_var,
      Some(self.ctl_next_call(span, &gen_var, None)),
    ));
    let forward: Vec<Statement<'a>> = if outer_gen {
      vec![
        self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &fwd_var,
          Some(self.yield_expr(span, false, self.ident_expr(span, &step_req))),
        ),
        self.assign_to(
          span,
          &step_var,
          self.ctl_next_call(span, &gen_var, Some(self.ident_expr(span, &fwd_var))),
        ),
      ]
    } else {
      vec![self.ctl_unhandled_throw(span, &step_req)]
    };
    // The clause call, retried after each forwarded request: a
    // `resume` re-entering `$drive` that meets an effect this handle
    // does not handle throws a `{ forward: req }` sentinel out of
    // `$drive`; the catch re-yields it to the enclosing generator
    // (when there is one) and re-drives the generator with the reply.
    let catch_forward: Vec<Statement<'a>> = if outer_gen {
      vec![
        self.assign_to(
          span,
          &feed_var,
          self.yield_expr(
            span,
            false,
            self.member_expr(span, self.ident_expr(span, &error_var), "forward"),
          ),
        ),
        self.assign_to(span, &has_feed_var, bool_literal(self, true)),
      ]
    } else {
      vec![
        self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &bad_var,
          Some(self.member_expr(span, self.ident_expr(span, &error_var), "forward")),
        ),
        self.ctl_unhandled_throw(span, &bad_var),
      ]
    };
    let catch_body: Vec<Statement<'a>> = vec![Statement::new_if_statement(
      span,
      Expression::new_logical_expression(
        span,
        self.ident_expr(span, &error_var),
        LogicalOperator::And,
        self.member_expr(span, self.ident_expr(span, &error_var), "forward"),
        &self.builder,
      ),
      self.block_statement(span, catch_forward),
      Some(
        self.else_statement(span, vec![Statement::new_throw_statement(
          span,
          self.ident_expr(span, &error_var),
          &self.builder,
        )]),
      ),
      &self.builder,
    )];
    let catch_param = oxc_ast::ast::CatchParameter::new(
      span,
      BindingPattern::new_binding_identifier(span, self.ident(&error_var), &self.builder),
      None,
      &self.builder,
    );
    let catch_clause = oxc_ast::ast::CatchClause::boxed(
      span,
      Some(catch_param),
      self.block_boxed(span, catch_body),
      &self.builder,
    );
    let invoke = Expression::new_conditional_expression(
      span,
      self.ident_expr(span, &has_feed_var),
      self.call_expr(span, self.ident_expr(span, &drive_var), vec![
        self.ident_expr(span, &feed_var),
      ]),
      handler_call(self, &handler_var, &step_req, &resume_var),
      &self.builder,
    );
    let try_block: Vec<Statement<'a>> = vec![
      self.assign_to(span, &result_var, invoke),
      self.assign_to(span, &settled_var, bool_literal(self, true)),
    ];
    let retry_loop: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &settled_var,
        Some(bool_literal(self, false)),
      ),
      self.declare_temp(span, &feed_var),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &has_feed_var,
        Some(bool_literal(self, false)),
      ),
      Statement::new_while_statement(
        span,
        negated(self, self.ident_expr(span, &settled_var)),
        self.block_statement(span, vec![Statement::new_try_statement(
          span,
          self.block_boxed(span, try_block),
          Some(catch_clause),
          None,
          &self.builder,
        )]),
        &self.builder,
      ),
    ];
    let handled_branch: Vec<Statement<'a>> = vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &handler_var,
        Some(handler_lookup(self, &step_req)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &used_var,
        Some(bool_literal(self, false)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Let,
        &live_var,
        Some(bool_literal(self, true)),
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &resume_var,
        Some(self.ctl_resume_arrow(span, &drive_var, &used_var, &live_var, &resume_param)),
      ),
    ]
    .into_iter()
    .chain(retry_loop)
    .chain([
      self.assign_to(span, &live_var, bool_literal(self, false)),
      Statement::new_break_statement(SPAN, None, &self.builder),
    ])
    .collect();
    let inline_loop: Vec<Statement<'a>> = vec![
      Statement::new_if_statement(
        span,
        self.member_expr(span, self.ident_expr(span, &step_var), "done"),
        self.block_statement(span, vec![
          self.assign_to(
            span,
            &result_var,
            applied(
              self,
              self.member_expr(span, self.ident_expr(span, &step_var), "value"),
            ),
          ),
          Statement::new_break_statement(SPAN, None, &self.builder),
        ]),
        None,
        &self.builder,
      ),
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &step_req,
        Some(self.member_expr(span, self.ident_expr(span, &step_var), "value")),
      ),
      Statement::new_if_statement(
        span,
        negated(self, handled_check(self, &step_req)),
        self.block_statement(span, forward),
        Some(self.else_statement(span, handled_branch)),
        &self.builder,
      ),
    ];
    block.push(Statement::new_while_statement(
      span,
      Expression::new_boolean_literal(span, true, &self.builder),
      self.block_statement(span, inline_loop),
      &self.builder,
    ));
    match target {
      ValueTarget::Assign(name) => {
        let name = name.clone();
        block.push(self.assign_to(span, &name, self.ident_expr(span, &result_var)));
      },
      ValueTarget::Return => {
        self.emit_return_into(
          span,
          Some(self.ident_expr(span, &result_var)),
          body,
          map,
          &mut block,
        );
      },
      ValueTarget::Discard => {
        block.push(self.expr_statement(span, self.ident_expr(span, &result_var)));
      },
    }
    sink.push(self.block_statement(span, block));
  }

  fn lower_args(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    args: &[ExprId],
    sink: &mut Vec<Statement<'a>>,
    first: Option<Expression<'a>>,
  ) -> ArenaVec<'a, Argument<'a>> {
    let call_args: Vec<CallArg> = args.iter().map(|arg| CallArg::Positional(*arg)).collect();
    self.lower_call_args(body, map, &call_args, sink, first)
  }

  /// Argument lists of a plain (non-constructor) call. Named arguments
  /// on such a call carry a diagnostic, so emission never reaches
  /// them; their values lower positionally as a fallback.
  fn lower_call_args(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    args: &[CallArg],
    sink: &mut Vec<Statement<'a>>,
    first: Option<Expression<'a>>,
  ) -> ArenaVec<'a, Argument<'a>> {
    let mut arguments = ArenaVec::new_in(&self.builder);
    if let Some(first) = first {
      arguments.push(Argument::from(first));
    }
    for arg in args {
      match arg {
        CallArg::Spread(value_id) => {
          let arg_span = span_of(map.expr_range(*value_id));
          let value = self.lower_expr(body, map, *value_id, sink);
          arguments.push(Argument::new_spread_element(arg_span, value, &self.builder));
        },
        CallArg::Positional(value_id)
        | CallArg::Named {
          value: value_id, ..
        } => {
          let value = self.lower_expr(body, map, *value_id, sink);
          arguments.push(Argument::from(value));
        },
      }
    }
    arguments
  }

  fn lower_ternary(
    &mut self,
    id: ExprId,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Option<Expression<'a>> {
    let (condition, then_tail, else_branch) = self.ternary_parts(body, id)?;
    let span = span_of(map.expr_range(id));
    let test = self.lower_expr(body, map, condition, sink);
    let consequent = self.lower_expr(body, map, then_tail, sink);
    let alternate = match else_branch {
      None => self.ident_expr(span, "undefined"),
      Some(else_id) => match body.exprs.get(else_id.index()) {
        Some(Expr::Block { .. }) => {
          let tail = Self::branch_tail(body, else_id)?;
          self.lower_expr(body, map, tail, sink)
        },
        Some(Expr::If { .. }) => self.lower_ternary(else_id, body, map, sink)?,
        _ => return None,
      },
    };
    Some(Expression::new_conditional_expression(
      span,
      test,
      consequent,
      alternate,
      &self.builder,
    ))
  }

  fn lower_pipe_expr(
    &mut self,
    left: ExprId,
    right: ExprId,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    if let Expr::Call { callee, args, .. } = body.expr(right).clone() {
      // A constructor call in pipe position takes the piped value as
      // its first (positional) field.
      if let Some(target) = self.ctor_of_expr(callee).cloned() {
        let mut all_args = vec![CallArg::Positional(left)];
        all_args.extend(args);
        return self.lower_construct(
          ConstructParts {
            target: &target,
            args: &all_args,
            span,
            call_id: Some(right),
          },
          body,
          map,
          sink,
        );
      }
      // A method call in pipe position goes through the same
      // `Type$name(receiver, …)` lowering as a direct call, with the
      // piped value as its first explicit argument.
      if let Some(call) = self.method_calls.get(&right.0).cloned() {
        let mut all_args = vec![CallArg::Positional(left)];
        all_args.extend(args);
        return self.lower_method_call(
          MethodCallParts {
            callee_id: callee,
            call: &call,
            args: &all_args,
            span,
          },
          body,
          map,
          sink,
        );
      }
      let saved_callee = self.callee.replace(callee);
      let lowered_callee = self.lower_expr(body, map, callee, sink);
      self.callee = saved_callee;
      let first = self.lower_expr(body, map, left, sink);
      let mut arguments = self.lower_call_args(body, map, &args, sink, Some(first));
      self.append_evidence_argument(span, &mut arguments, self.callee_needs_evidence(callee));
      let call = Expression::new_call_expression(
        span,
        lowered_callee,
        None,
        arguments,
        false,
        &self.builder,
      );
      self.delegate_if_gen(span, callee, call)
    } else if let Some((param, inner)) = self.synthetic_capture_body(body, right) {
      // `x |> _.field` / `x |> f >> g`: the synthetic capture
      // closure inlines around the piped value, as in
      // `try_inline_synthetic_call`.
      let first = self.lower_expr(body, map, left, sink);
      self.push_scope();
      self.bind_param_value(&param, first, span, sink);
      let value = self.lower_expr(body, map, inner, sink);
      self.pop_scope();
      value
    } else {
      let saved_callee = self.callee.replace(right);
      let lowered_callee = self.lower_expr(body, map, right, sink);
      self.callee = saved_callee;
      let first = self.lower_expr(body, map, left, sink);
      let mut arguments = self.lower_args(body, map, &[], sink, Some(first));
      self.append_evidence_argument(span, &mut arguments, self.callee_needs_evidence(right));
      let call = Expression::new_call_expression(
        span,
        lowered_callee,
        None,
        arguments,
        false,
        &self.builder,
      );
      self.delegate_if_gen(span, right, call)
    }
  }

  fn lower_binary_expr(
    &mut self,
    id: ExprId,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let Expr::Binary { op, left, right } = body.expr(id).clone() else {
      return Expression::new_null_literal(span, &self.builder);
    };
    match op {
      BinaryOp::Equal | BinaryOp::NotEqual => self.lower_equality(id, body, map, sink),
      BinaryOp::And | BinaryOp::Or => {
        let left = self.lower_expr(body, map, left, sink);
        let right = self.lower_expr(body, map, right, sink);
        Expression::new_logical_expression(
          span,
          left,
          if op == BinaryOp::And {
            LogicalOperator::And
          } else {
            LogicalOperator::Or
          },
          right,
          &self.builder,
        )
      },
      _ => {
        let left = self.lower_expr(body, map, left, sink);
        let right = self.lower_expr(body, map, right, sink);
        Expression::new_binary_expression(span, left, binary_operator(op), right, &self.builder)
      },
    }
  }

  fn lower_array_like(
    &mut self,
    elements: &[ExprId],
    empty_is_undefined: bool,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    if elements.is_empty() && empty_is_undefined {
      // `()` — the unit — as `undefined`.
      return self.ident_expr(span, "undefined");
    }
    let mut lowered = ArenaVec::new_in(&self.builder);
    for element in elements {
      let element_span = span_of(map.expr_range(*element));
      if let Some(Expr::Spread(inner)) = body.exprs.get(element.index()) {
        let inner = *inner;
        let value = self.lower_expr(body, map, inner, sink);
        lowered.push(ArrayExpressionElement::new_spread_element(
          element_span,
          value,
          &self.builder,
        ));
      } else {
        let value = self.lower_expr(body, map, *element, sink);
        lowered.push(value.into());
      }
    }
    Expression::new_array_expression(span, lowered, &self.builder)
  }

  fn lower_record_expr(
    &mut self,
    fields: &[togi_hir::RecordField],
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let mut properties = ArenaVec::new_in(&self.builder);
    for field in fields {
      if let RecordField::Spread(value_id) = field {
        let field_span = span_of(map.expr_range(*value_id));
        let value = self.lower_expr(body, map, *value_id, sink);
        properties.push(ObjectPropertyKind::SpreadProperty(SpreadElement::boxed(
          field_span,
          value,
          &self.builder,
        )));
        continue;
      }
      let RecordField::Field {
        key,
        value: value_id,
      } = field
      else {
        continue;
      };
      let field_span = span_of(map.expr_range(*value_id));
      let value = self.lower_expr(body, map, *value_id, sink);
      let shorthand = matches!(body.exprs.get(value_id.index()), Some(Expr::Name(name)) if *name == *key && self.lookup(name) == *key && self.ctor_of_expr(*value_id).is_none() && self.guard_path_expr(field_span, name).is_none());
      let key = if is_valid_ident(key) {
        PropertyKey::new_static_identifier(field_span, self.ident(key), &self.builder)
      } else {
        PropertyKey::new_static_string_literal(field_span, self.alloc(key), None, &self.builder)
      };
      let property =
        oxc_ast::ast::ObjectProperty::boxed(field_span, key, value, shorthand, &self.builder);
      properties.push(ObjectPropertyKind::ObjectProperty(property));
    }
    Expression::new_object_expression(span, properties, &self.builder)
  }

  /// A JSX element/fragment as a call of the standard automatic JSX
  /// runtime (ADR-0018): `_jsx(tag, props)` / `_jsxs(tag, props)` with
  /// `key` as the third argument, `children` inside props (a single
  /// child directly, two or more as an array — which selects `jsxs`).
  /// No custom helper is invented: the runtime is `react/jsx-runtime`.
  #[allow(
    clippy::too_many_lines,
    reason = "one function builds the tag, props (incl. key/children) and the runtime call"
  )]
  fn lower_jsx_expr(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    let Expr::Jsx {
      tag,
      attributes,
      children,
    } = body.expr(id).clone()
    else {
      return Expression::new_null_literal(span, &self.builder);
    };
    let tag_expr = match &tag {
      JsxTag::Intrinsic(name) =>
        Expression::new_string_literal(span, self.alloc(name), None, &self.builder),
      JsxTag::Component(component) => {
        // The JSX runtime calls the tag with the props alone, so a
        // component whose row needs evidence must be wrapped to
        // capture the evidence in scope here: `($props) =>
        // Badge($props, $h)`. The callee marker suppresses the plain
        // name lowering's own wrap so the tag is wrapped exactly once,
        // for every tag shape (name, member, path, …).
        let needs_evidence = self.expr_needs_evidence(*component);
        let saved_callee = self.callee.replace(*component);
        let value = self.lower_expr(body, map, *component, sink);
        self.callee = saved_callee;
        if needs_evidence {
          self.evidence_forwarding_arrow(span, *component, value)
        } else {
          value
        }
      },
      JsxTag::Fragment => {
        self.fragment_used = true;
        self.ident_expr(span, &self.fragment_helper.clone())
      },
    };
    let mut properties = ArenaVec::new_in(&self.builder);
    let mut key_expr: Option<Expression<'a>> = None;
    for attribute in &attributes {
      match attribute {
        JsxAttribute::Spread(value_id) => {
          let attr_span = span_of(map.expr_range(*value_id));
          let value = self.lower_expr(body, map, *value_id, sink);
          properties.push(ObjectPropertyKind::SpreadProperty(SpreadElement::boxed(
            attr_span,
            value,
            &self.builder,
          )));
        },
        JsxAttribute::Field {
          key,
          value: value_id,
        } => {
          let attr_span = span_of(map.expr_range(*value_id));
          let value = self.lower_expr(body, map, *value_id, sink);
          if key == "key" {
            // The automatic runtime convention: `key` is the third
            // argument, never a prop. A later `key` wins, as in props.
            key_expr = Some(value);
            continue;
          }
          let property_key = if is_valid_ident(key) {
            PropertyKey::new_static_identifier(attr_span, self.ident(key), &self.builder)
          } else {
            PropertyKey::new_static_string_literal(attr_span, self.alloc(key), None, &self.builder)
          };
          properties.push(ObjectPropertyKind::ObjectProperty(
            oxc_ast::ast::ObjectProperty::boxed(
              attr_span,
              property_key,
              value,
              false,
              &self.builder,
            ),
          ));
        },
      }
    }
    if children.len() == 1 {
      let child = children[0];
      let child_span = span_of(map.expr_range(child));
      let value = self.lower_expr(body, map, child, sink);
      properties.push(ObjectPropertyKind::ObjectProperty(
        oxc_ast::ast::ObjectProperty::boxed(
          child_span,
          PropertyKey::new_static_identifier(child_span, self.ident("children"), &self.builder),
          value,
          false,
          &self.builder,
        ),
      ));
    } else if children.len() > 1 {
      let mut elements = ArenaVec::new_in(&self.builder);
      let mut first_span = span;
      for (index, child) in children.iter().enumerate() {
        let child_span = span_of(map.expr_range(*child));
        if index == 0 {
          first_span = child_span;
        }
        let value = self.lower_expr(body, map, *child, sink);
        elements.push(ArrayExpressionElement::from(value));
      }
      let array = Expression::new_array_expression(first_span, elements, &self.builder);
      properties.push(ObjectPropertyKind::ObjectProperty(
        oxc_ast::ast::ObjectProperty::boxed(
          first_span,
          PropertyKey::new_static_identifier(first_span, self.ident("children"), &self.builder),
          array,
          false,
          &self.builder,
        ),
      ));
    }
    let props = Expression::new_object_expression(span, properties, &self.builder);
    let (helper, used) = if children.len() > 1 {
      (self.jsxs_helper.clone(), &mut self.jsxs_used)
    } else {
      (self.jsx_helper.clone(), &mut self.jsx_used)
    };
    *used = true;
    let mut args = vec![tag_expr, props];
    if let Some(key_expr) = key_expr {
      args.push(key_expr);
    }
    self.call_expr(span, self.ident_expr(span, &helper), args)
  }

  /// An object literal from key/value pairs (variant tags, struct
  /// fields, `Ok`/`Err` results), each key a static identifier when it
  /// is a valid one and a string literal otherwise.
  fn make_object(&self, span: Span, properties: Vec<(String, Expression<'a>)>) -> Expression<'a> {
    let mut lowered = ArenaVec::new_in(&self.builder);
    for (key, value) in properties {
      let property_key = if is_valid_ident(&key) {
        PropertyKey::new_static_identifier(span, self.ident(&key), &self.builder)
      } else {
        PropertyKey::new_static_string_literal(span, self.alloc(&key), None, &self.builder)
      };
      let property =
        oxc_ast::ast::ObjectProperty::boxed(span, property_key, value, false, &self.builder);
      lowered.push(ObjectPropertyKind::ObjectProperty(property));
    }
    Expression::new_object_expression(span, lowered, &self.builder)
  }

  fn undefined_expr(&self, span: Span) -> Expression<'a> {
    self.ident_expr(span, "undefined")
  }

  /// A `return` statement for the function currently being lowered,
  /// applying the ADR-0015 `?? undefined` normalisation when that
  /// function is exported and returns a top-level `Option<T>`.
  fn make_return_statement(&self, span: Span, argument: Option<Expression<'a>>) -> Statement<'a> {
    let argument = argument.map(|value| self.normalized_return_expr(span, value));
    Statement::new_return_statement(span, argument, &self.builder)
  }

  /// `value ?? undefined` when the ADR-0015 normalisation applies to
  /// the function currently being lowered, else `value` unchanged.
  fn normalized_return_expr(&self, span: Span, value: Expression<'a>) -> Expression<'a> {
    if self.normalize_option_return {
      Expression::new_logical_expression(
        span,
        value,
        LogicalOperator::Coalesce,
        self.undefined_expr(span),
        &self.builder,
      )
    } else {
      value
    }
  }

  /// `if (!(test)) { throw new Error("contract violation: …"); }`
  /// for one contract clause (ADR-0029).
  #[allow(
    clippy::format_push_string,
    reason = "assembling one contract-violation message"
  )]
  fn contract_check(
    &self,
    span: Span,
    test: Expression<'a>,
    kind: &str,
    clause_name: Option<&str>,
  ) -> Statement<'a> {
    let mut message = format!("contract violation: {kind} in {}", self.contract_fn_name);
    if let Some(name) = clause_name {
      message.push_str(&format!(" ({name})"));
    }
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::from(Expression::new_string_literal(
      span,
      self.alloc(&message),
      None,
      &self.builder,
    )));
    let error = Expression::new_new_expression(
      span,
      self.ident_expr(span, "Error"),
      None,
      arguments,
      &self.builder,
    );
    let throw = Statement::new_throw_statement(span, error, &self.builder);
    let negated =
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, test, &self.builder);
    Statement::new_if_statement(
      span,
      negated,
      self.block_statement(span, vec![throw]),
      None,
      &self.builder,
    )
  }

  /// Emits a return of `argument` into `sink` (ADR-0029): with no
  /// `#[ensures(...)]` clauses this is exactly
  /// [`Self::make_return_statement`]; otherwise the (ADR-0015
  /// normalised) value is bound to a fresh temporary, each ensures
  /// clause is checked in source order with `result` bound to that
  /// temporary, and the temporary is returned.
  fn emit_return_into(
    &mut self,
    span: Span,
    argument: Option<Expression<'a>>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    if self.ensures.is_empty() && self.refinement_returns.is_empty() {
      sink.push(self.make_return_statement(span, argument));
      return;
    }
    let value = argument.map_or_else(
      || self.undefined_expr(span),
      |value| self.normalized_return_expr(span, value),
    );
    let temp = self.fresh_temp();
    sink.push(self.variable_statement(span, VariableDeclarationKind::Const, &temp, Some(value)));
    let ensures = self.ensures.clone();
    let refinement_returns = self.refinement_returns.clone();
    self.push_inline_scope();
    if let Some(scope) = self.scopes.last_mut() {
      scope.map.insert("result".to_owned(), temp.clone());
      scope.map.insert("self".to_owned(), temp.clone());
      scope.js_names.insert(temp.clone());
    }
    for clause in &ensures {
      let clause_span = span_of(map.expr_range(clause.expr));
      let test = self.lower_expr(body, map, clause.expr, sink);
      sink.push(self.contract_check(clause_span, test, "ensures", clause.name.as_deref()));
    }
    for guard in &refinement_returns {
      let guard_span = span_of(map.expr_range(guard.expr));
      let test = self.lower_expr(body, map, guard.expr, sink);
      sink.push(self.refinement_check(
        guard_span,
        test,
        &format!("return value in {}", self.contract_fn_name),
      ));
    }
    self.pop_scope();
    sink.push(Statement::new_return_statement(
      span,
      Some(self.ident_expr(span, &temp)),
      &self.builder,
    ));
  }

  /// Emits the `#[requires(...)]` checks (ADR-0029) at a function's
  /// entry, in source order, into `sink`.
  fn emit_requires(&mut self, body: &Body, map: &BodySourceMap, sink: &mut Vec<Statement<'a>>) {
    for clause in body.requires.clone() {
      let span = span_of(map.expr_range(clause.expr));
      let test = self.lower_expr(body, map, clause.expr, sink);
      sink.push(self.contract_check(span, test, "requires", clause.name.as_deref()));
    }
  }

  /// Emits the parameter refinement checks (ADR-0029) at a function's
  /// entry, in source order, into `sink`: `self` is bound to the
  /// guarded parameter's JavaScript name.
  fn emit_refinement_params(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    for guard in body.refinements.clone() {
      let togi_hir::RefinementTarget::Param(index) = guard.target else {
        continue;
      };
      let Some(param) = body.params.get(index) else {
        continue;
      };
      let span = span_of(map.expr_range(guard.expr));
      let js_name = self.lookup(&param.name);
      self.push_inline_scope();
      if let Some(scope) = self.scopes.last_mut() {
        scope.map.insert("self".to_owned(), js_name.clone());
        scope.js_names.insert(js_name);
      }
      let test = self.lower_expr(body, map, guard.expr, sink);
      self.pop_scope();
      sink.push(self.refinement_check(
        span,
        test,
        &format!("parameter `{}` in {}", param.name, self.contract_fn_name),
      ));
    }
  }

  /// `if (!(test)) { throw new Error("refinement violation: …"); }`
  /// for one refinement predicate (ADR-0029).
  fn refinement_check(&self, span: Span, test: Expression<'a>, what: &str) -> Statement<'a> {
    let message = format!("refinement violation: {what}");
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::from(Expression::new_string_literal(
      span,
      self.alloc(&message),
      None,
      &self.builder,
    )));
    let error = Expression::new_new_expression(
      span,
      self.ident_expr(span, "Error"),
      None,
      arguments,
      &self.builder,
    );
    let throw = Statement::new_throw_statement(span, error, &self.builder);
    let negated =
      Expression::new_unary_expression(span, UnaryOperator::LogicalNot, test, &self.builder);
    Statement::new_if_statement(
      span,
      negated,
      self.block_statement(span, vec![throw]),
      None,
      &self.builder,
    )
  }

  /// `base.name` as a static member expression.
  fn member_expr(&self, span: Span, base: Expression<'a>, name: &str) -> Expression<'a> {
    let property = IdentifierName::new(span, self.ident(name), &self.builder);
    Expression::new_static_member_expression(span, base, property, false, &self.builder)
  }

  /// A call expression from already-lowered parts.
  fn call_expr(
    &self,
    span: Span,
    callee: Expression<'a>,
    args: Vec<Expression<'a>>,
  ) -> Expression<'a> {
    let mut arguments = ArenaVec::new_in(&self.builder);
    for arg in args {
      arguments.push(Argument::from(arg));
    }
    Expression::new_call_expression(span, callee, None, arguments, false, &self.builder)
  }

  /// `Symbol.for('togi.none:<n>')` (ADR-0015's nested-`None` marker).
  fn none_symbol_expr(&self, span: Span, level: usize) -> Expression<'a> {
    let key = format!("togi.none:{level}");
    let callee = self.member_expr(span, self.ident_expr(span, "Symbol"), "for");
    self.call_expr(span, callee, vec![Expression::new_string_literal(
      span,
      self.alloc(&key),
      None,
      &self.builder,
    )])
  }

  /// `Symbol.for('togi.none:' + <depth expression>)`, the dynamic
  /// form used when a generic/`Unknown` payload can carry a marker
  /// of any depth.
  fn none_symbol_dynamic_expr(&self, span: Span, depth: Expression<'a>) -> Expression<'a> {
    let key = Expression::new_binary_expression(
      span,
      Expression::new_string_literal(span, self.alloc("togi.none:"), None, &self.builder),
      BinaryOperator::Addition,
      depth,
      &self.builder,
    );
    let callee = self.member_expr(span, self.ident_expr(span, "Symbol"), "for");
    self.call_expr(span, callee, vec![key])
  }

  /// `parseInt(Symbol.keyFor(<expr>).slice(10), 10)`: the depth of
  /// a nested-`None` marker (the prefix `togi.none:` is 10 bytes).
  fn none_depth_expr(
    &self,
    span: Span,
    mut make: impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    let key_for = self.call_expr(
      span,
      self.member_expr(span, self.ident_expr(span, "Symbol"), "keyFor"),
      vec![make()],
    );
    let sliced = self.call_expr(span, self.member_expr(span, key_for, "slice"), vec![
      self.lower_number(span, "10"),
    ]);
    self.call_expr(span, self.ident_expr(span, "parseInt"), vec![
      sliced,
      self.lower_number(span, "10"),
    ])
  }

  /// Whether the expression is a `togi.none:n` marker symbol:
  /// `typeof e === 'symbol' && Symbol.keyFor(e) !== undefined &&
  /// Symbol.keyFor(e).startsWith('togi.none:')`.
  fn is_none_symbol_expr(
    &self,
    span: Span,
    make: &mut impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    let typed = Expression::new_binary_expression(
      span,
      Expression::new_unary_expression(span, UnaryOperator::Typeof, make(), &self.builder),
      BinaryOperator::StrictEquality,
      Expression::new_string_literal(span, self.alloc("symbol"), None, &self.builder),
      &self.builder,
    );
    let registered = Expression::new_binary_expression(
      span,
      self.symbol_key_for_expr(span, make()),
      BinaryOperator::StrictInequality,
      self.undefined_expr(span),
      &self.builder,
    );
    let prefixed = self.call_expr(
      span,
      self.member_expr(span, self.symbol_key_for_expr(span, make()), "startsWith"),
      vec![Expression::new_string_literal(
        span,
        self.alloc("togi.none:"),
        None,
        &self.builder,
      )],
    );
    self.and_all(span, vec![typed, registered, prefixed])
  }

  /// `Symbol.keyFor(<expr>)`.
  fn symbol_key_for_expr(&self, span: Span, expr: Expression<'a>) -> Expression<'a> {
    self.call_expr(
      span,
      self.member_expr(span, self.ident_expr(span, "Symbol"), "keyFor"),
      vec![expr],
    )
  }

  fn conditional_expr(
    &self,
    span: Span,
    test: Expression<'a>,
    consequent: Expression<'a>,
    alternate: Expression<'a>,
  ) -> Expression<'a> {
    Expression::new_conditional_expression(span, test, consequent, alternate, &self.builder)
  }

  /// `<e> === Symbol.for('togi.none:<level>')`.
  fn is_none_level_expr(&self, span: Span, expr: Expression<'a>, level: usize) -> Expression<'a> {
    Expression::new_binary_expression(
      span,
      expr,
      BinaryOperator::StrictEquality,
      self.none_symbol_expr(span, level),
      &self.builder,
    )
  }

  /// Encodes a payload of type `payload_ty` as an `Option` value
  /// (ADR-0015): the identity when the payload cannot be empty;
  /// otherwise an empty payload (`undefined`, or a marker `n`)
  /// becomes marker `n + 1` so `Some(None)` never collapses into
  /// `None`. `make` rebuilds the payload expression per use; it
  /// must be cheap and side-effect free (a temporary, a parameter,
  /// or a rebuilt pure path).
  fn encode_some_expr(
    &self,
    span: Span,
    payload_ty: &togi_types::Type,
    make: impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    if !payload_ty.may_be_empty() {
      let mut make = make;
      return make();
    }
    let mut make = make;
    if let Some(max) = payload_ty.none_marker_max() {
      let mut alternate = make();
      for level in (1 ..= max).rev() {
        alternate = self.conditional_expr(
          span,
          self.is_none_level_expr(span, make(), level),
          self.none_symbol_expr(span, level + 1),
          alternate,
        );
      }
      let is_null = Expression::new_binary_expression(
        span,
        make(),
        BinaryOperator::Equality,
        Expression::new_null_literal(span, &self.builder),
        &self.builder,
      );
      self.conditional_expr(span, is_null, self.none_symbol_expr(span, 1), alternate)
    } else {
      let is_null = Expression::new_binary_expression(
        span,
        make(),
        BinaryOperator::Equality,
        Expression::new_null_literal(span, &self.builder),
        &self.builder,
      );
      let deeper = {
        let depth = Expression::new_binary_expression(
          span,
          self.none_depth_expr(span, &mut make),
          BinaryOperator::Addition,
          self.lower_number(span, "1"),
          &self.builder,
        );
        self.none_symbol_dynamic_expr(span, depth)
      };
      self.conditional_expr(
        span,
        is_null,
        self.none_symbol_expr(span, 1),
        self.conditional_expr(
          span,
          self.is_none_symbol_expr(span, &mut make),
          deeper,
          make(),
        ),
      )
    }
  }

  /// Decodes an encoded `Option<T>` value to the encoded `T`
  /// (ADR-0015): the identity when `T` cannot be empty; otherwise
  /// a marker `n` shifts down one level (marker 1 is the empty
  /// `T`: `undefined`), the mirror image of [`Self::encode_some_expr`].
  fn decode_option_expr(
    &self,
    span: Span,
    payload_ty: &togi_types::Type,
    make: impl FnMut() -> Expression<'a>,
  ) -> Expression<'a> {
    if !payload_ty.may_be_empty() {
      let mut make = make;
      return make();
    }
    let mut make = make;
    match payload_ty.none_marker_max() {
      Some(max) => {
        let mut alternate = make();
        for level in (1 ..= max + 1).rev() {
          let shifted = if level == 1 {
            self.undefined_expr(span)
          } else {
            self.none_symbol_expr(span, level - 1)
          };
          alternate = self.conditional_expr(
            span,
            self.is_none_level_expr(span, make(), level),
            shifted,
            alternate,
          );
        }
        alternate
      },
      None => self.conditional_expr(
        span,
        self.is_none_symbol_expr(span, &mut make),
        self.conditional_expr(
          span,
          Expression::new_binary_expression(
            span,
            self.none_depth_expr(span, &mut make),
            BinaryOperator::StrictEquality,
            self.lower_number(span, "1"),
            &self.builder,
          ),
          self.undefined_expr(span),
          self.none_symbol_dynamic_expr(
            span,
            Expression::new_binary_expression(
              span,
              self.none_depth_expr(span, &mut make),
              BinaryOperator::Subtraction,
              self.lower_number(span, "1"),
              &self.builder,
            ),
          ),
        ),
        make(),
      ),
    }
  }

  /// Rebuilds a side-effect-free expression (identifier, literal,
  /// or a member/index chain of them) from its shape; `None` for
  /// anything that must be evaluated only once.
  fn rebuild_pure(&self, span: Span, expr: &Expression<'a>) -> Option<Expression<'a>> {
    match expr {
      Expression::Identifier(reference) => {
        let name = reference.name.as_str().to_owned();
        Some(self.ident_expr(span, &name))
      },
      Expression::StringLiteral(literal) => Some(Expression::new_string_literal(
        span,
        self.alloc(literal.value.as_str()?),
        None,
        &self.builder,
      )),
      Expression::NumericLiteral(literal) =>
        Some(self.lower_number(span, &literal.value.to_string())),
      Expression::BooleanLiteral(literal) => Some(Expression::new_boolean_literal(
        span,
        literal.value,
        &self.builder,
      )),
      Expression::NullLiteral(_) => Some(Expression::new_null_literal(span, &self.builder)),
      Expression::StaticMemberExpression(member) => {
        let object = self.rebuild_pure(span, &member.object)?;
        let property = member.property.name.as_str().to_owned();
        Some(self.member_expr(span, object, &property))
      },
      Expression::ComputedMemberExpression(member) => {
        let object = self.rebuild_pure(span, &member.object)?;
        let index = self.rebuild_pure(span, &member.expression)?;
        Some(Expression::new_computed_member_expression(
          span,
          object,
          index,
          false,
          &self.builder,
        ))
      },
      Expression::UnaryExpression(unary) => {
        let argument = self.rebuild_pure(span, &unary.argument)?;
        Some(Expression::new_unary_expression(
          span,
          unary.operator,
          argument,
          &self.builder,
        ))
      },
      _ => None,
    }
  }

  /// Encodes an already-lowered `Some` payload expression whose
  /// type may be empty: pure shapes rebuild per use, anything else
  /// is evaluated once into a temporary in `sink` first.
  fn encode_some_value(
    &mut self,
    span: Span,
    payload_ty: &togi_types::Type,
    value: Expression<'a>,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    if !payload_ty.may_be_empty() || self.rebuild_pure(span, &value).is_none() {
      if !payload_ty.may_be_empty() {
        return value;
      }
      let temp = self.fresh_temp();
      sink.push(self.variable_statement(span, VariableDeclarationKind::Const, &temp, Some(value)));
      return self.encode_some_expr(span, payload_ty, || self.ident_expr(span, &temp));
    }
    self.encode_some_expr(span, payload_ty, || {
      self
        .rebuild_pure(span, &value)
        .unwrap_or_else(|| self.undefined_expr(span))
    })
  }

  fn field_key(target: &ConstructorTarget, index: usize) -> String {
    // A variant's unnamed single field is stored under `value` (ADR-0021).
    if target.kind == ConstructorKind::Variant
      && target.fields.len() == 1
      && target.fields[0].is_none()
    {
      return "value".to_owned();
    }
    target
      .fields
      .get(index)
      .cloned()
      .flatten()
      .unwrap_or_else(|| index.to_string())
  }

  /// Builds the runtime value of a constructor call from resolved
  /// per-field slots (declaration order) plus any extra named arguments.
  fn build_construct(
    &self,
    span: Span,
    target: &ConstructorTarget,
    slots: Vec<Option<Expression<'a>>>,
    extras: Vec<(String, Expression<'a>)>,
  ) -> Expression<'a> {
    let first_slot = |slots: Vec<Option<Expression<'a>>>| {
      slots
        .into_iter()
        .next()
        .flatten()
        .unwrap_or_else(|| self.undefined_expr(span))
    };
    match target.kind {
      ConstructorKind::Struct => {
        let is_newtype = target.fields.len() == 1 && target.fields[0].is_none();
        if is_newtype {
          return first_slot(slots);
        }
        let mut properties = Vec::new();
        for (index, value) in slots.into_iter().enumerate() {
          if let Some(value) = value {
            properties.push((Self::field_key(target, index), value));
          }
        }
        properties.extend(extras);
        self.make_object(span, properties)
      },
      ConstructorKind::Variant => {
        if target.fields.is_empty() {
          return Expression::new_string_literal(
            span,
            self.alloc(&target.name),
            None,
            &self.builder,
          );
        }
        let mut properties = vec![(
          target.tag.clone(),
          Expression::new_string_literal(span, self.alloc(&target.name), None, &self.builder),
        )];
        for (index, value) in slots.into_iter().enumerate() {
          if let Some(value) = value {
            properties.push((Self::field_key(target, index), value));
          }
        }
        properties.extend(extras);
        self.make_object(span, properties)
      },
      ConstructorKind::Some => first_slot(slots),
      ConstructorKind::None => self.undefined_expr(span),
      ConstructorKind::Ok => self.make_object(span, vec![
        (
          "ok".to_owned(),
          Expression::new_boolean_literal(span, true, &self.builder),
        ),
        ("value".to_owned(), first_slot(slots)),
      ]),
      ConstructorKind::Err => self.make_object(span, vec![
        (
          "ok".to_owned(),
          Expression::new_boolean_literal(span, false, &self.builder),
        ),
        ("error".to_owned(), first_slot(slots)),
      ]),
    }
  }

  /// Resolves constructor arguments to per-field slots: positionals fill
  /// declaration slots in order, named arguments fill their field (or
  /// become extra properties when the field is not declared).
  fn resolve_slots(
    target: &ConstructorTarget,
    args: Vec<(Option<String>, Expression<'a>)>,
  ) -> (Vec<Option<Expression<'a>>>, Vec<(String, Expression<'a>)>) {
    let mut slots: Vec<Option<Expression<'a>>> = (0 .. target.fields.len()).map(|_| None).collect();
    let mut extras = Vec::new();
    let mut positional = 0_usize;
    for (key, value) in args {
      match key {
        None => {
          if positional < slots.len() {
            slots[positional] = Some(value);
          } else {
            extras.push((positional.to_string(), value));
          }
          positional += 1;
        },
        Some(key) => {
          if let Some(index) = target
            .fields
            .iter()
            .position(|field| field.as_deref() == Some(key.as_str()))
          {
            slots[index] = Some(value);
          } else {
            extras.push((key, value));
          }
        },
      }
    }
    (slots, extras)
  }

  /// A constructor used as a value: an inline arrow whose parameters
  /// are the declared fields (ADR-0021). No helper is emitted; the
  /// arrow body is the same construction a call would build.
  fn lower_constructor_value(
    &self,
    span: Span,
    target: &ConstructorTarget,
    payload_ty: Option<&togi_types::Type>,
  ) -> Expression<'a> {
    let mut params: Vec<String> = Vec::new();
    for (index, field) in target.fields.iter().enumerate() {
      let mut name = field
        .clone()
        .filter(|name| is_valid_ident(name))
        .unwrap_or_else(|| format!("_p{index}"));
      while params.contains(&name) {
        name.push('_');
      }
      params.push(name);
    }
    let slots: Vec<Option<Expression<'a>>> = params
      .iter()
      .map(|name| Some(self.ident_expr(span, name)))
      .collect();
    // A `Some` used as a function value encodes its parameter
    // exactly like a directly written `Some(…)` call (ADR-0015).
    let body = match payload_ty {
      Some(payload_ty) if target.kind == ConstructorKind::Some =>
        self.encode_some_expr(span, payload_ty, || self.ident_expr(span, &params[0])),
      _ => self.build_construct(span, target, slots, Vec::new()),
    };
    let formal = self.formal_params(&params, &[], span);
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(body),
      &self.builder,
    )
  }

  fn lower_template_expr(
    &mut self,
    quasis: &[String],
    exprs: &[ExprId],
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let mut lowered_exprs = ArenaVec::new_in(&self.builder);
    for expr in exprs {
      let value = self.lower_expr(body, map, *expr, sink);
      lowered_exprs.push(value);
    }
    let mut lowered_quasis = ArenaVec::new_in(&self.builder);
    let count = quasis.len();
    for (index, quasi) in quasis.iter().enumerate() {
      let element = TemplateElement::new(
        span,
        TemplateElementValue {
          raw: self.alloc(quasi).into(),
          cooked: Some(self.alloc(quasi).into()),
        },
        index + 1 == count,
        &self.builder,
      );
      lowered_quasis.push(element);
    }
    Expression::new_template_literal(span, lowered_quasis, lowered_exprs, &self.builder)
  }

  fn lower_if_expr(
    &mut self,
    id: ExprId,
    parts: IfParts,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = parts.span;
    self.lower_ternary(id, body, map, sink).unwrap_or_else(|| {
      let temp = self.fresh_temp();
      sink.push(self.declare_temp(span, &temp));
      self.lower_if_to_target(parts, &ValueTarget::assign(&temp), body, map, sink);
      self.ident_expr(span, &temp)
    })
  }

  /// One `key: value` property of a struct-update object.
  fn field_property(&self, span: Span, key: &str, value: Expression<'a>) -> ObjectPropertyKind<'a> {
    let property_key = if is_valid_ident(key) {
      PropertyKey::new_static_identifier(span, self.ident(key), &self.builder)
    } else {
      PropertyKey::new_static_string_literal(span, self.alloc(key), None, &self.builder)
    };
    ObjectPropertyKind::ObjectProperty(oxc_ast::ast::ObjectProperty::boxed(
      span,
      property_key,
      value,
      false,
      &self.builder,
    ))
  }

  fn lower_construct(
    &mut self,
    parts: ConstructParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let ConstructParts {
      target,
      args,
      span,
      call_id,
    } = parts;
    let multi_named = target.fields.len() > 1 && target.fields.iter().all(Option::is_some);
    // Constructor punning (ADR-0021): a bare name argument naming a field
    // is that field (`Config(host, port)`), in any order.
    let pun_field = |value: ExprId| -> Option<String> {
      if !multi_named {
        return None;
      }
      match body.exprs.get(value.index()) {
        Some(Expr::Name(name))
          if target
            .fields
            .iter()
            .any(|field| field.as_deref() == Some(name.as_str())) =>
          Some(name.clone()),
        _ => None,
      }
    };
    // A struct update (`Point(...p, x: 5)`, ADR-0021) is a record spread
    // followed by the written fields. Resolution guarantees the spread is
    // the sole first argument of a multi-field struct call; a base that
    // is not provably the same struct still spreads the same way.
    if target.kind == ConstructorKind::Struct
      && target.fields.len() > 1
      && args.iter().any(|arg| matches!(arg, CallArg::Spread(_)))
    {
      let mut properties = ArenaVec::new_in(&self.builder);
      for arg in args {
        match arg {
          CallArg::Spread(value) => {
            let value_span = span_of(map.expr_range(*value));
            let spread_value = self.lower_expr(body, map, *value, sink);
            properties.push(ObjectPropertyKind::SpreadProperty(SpreadElement::boxed(
              value_span,
              spread_value,
              &self.builder,
            )));
          },
          CallArg::Named { key, value } => {
            let value_span = span_of(map.expr_range(*value));
            let lowered_value = self.lower_expr(body, map, *value, sink);
            properties.push(self.field_property(value_span, key, lowered_value));
          },
          CallArg::Positional(value) => {
            let value_span = span_of(map.expr_range(*value));
            let lowered_value = self.lower_expr(body, map, *value, sink);
            if let Some(field) = pun_field(*value) {
              properties.push(self.field_property(value_span, &field, lowered_value));
            }
          },
        }
      }
      return Expression::new_object_expression(span, properties, &self.builder);
    }
    let mut lowered = Vec::new();
    for arg in args {
      match arg {
        CallArg::Positional(value) | CallArg::Spread(value) => {
          let field = pun_field(*value);
          let value = self.lower_expr(body, map, *value, sink);
          lowered.push((field, value));
        },
        CallArg::Named { key, value } => {
          let value = self.lower_expr(body, map, *value, sink);
          lowered.push((Some(key.clone()), value));
        },
      }
    }
    let (mut slots, extras) = Self::resolve_slots(target, lowered);
    // `Some(x)` with a possibly-empty payload type wraps an empty
    // `x` in the next `togi.none:n` marker (ADR-0015); the payload
    // was evaluated exactly once above.
    if target.kind == ConstructorKind::Some
      && let Some(payload_ty) = call_id.and_then(|id| self.some_payloads.get(&id.0).cloned())
      && let Some(slot) = slots.first_mut()
      && slot.is_some()
    {
      let value = slot.take().expect("checked above");
      *slot = Some(self.encode_some_value(span, &payload_ty, value, sink));
    }
    self.build_construct(span, target, slots, extras)
  }

  /// Evaluates call argument `index` once into a temporary
  /// declared in `sink` (before any branch the method emits, so
  /// eager arguments stay eager and closures are created once),
  /// and returns the temporary's name.
  fn arg_temp(
    &mut self,
    args: &[CallArg],
    index: usize,
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> String {
    let temp = self.fresh_temp();
    let (value_span, value) = match args.get(index) {
      Some(CallArg::Positional(id) | CallArg::Named { value: id, .. }) => {
        let arg_span = span_of(map.expr_range(*id));
        (arg_span, self.lower_expr(body, map, *id, sink))
      },
      _ => (span, self.undefined_expr(span)),
    };
    sink.push(self.variable_statement(
      value_span,
      VariableDeclarationKind::Const,
      &temp,
      Some(value),
    ));
    temp
  }

  /// The `index`-th call argument's expression, positional or named.
  fn call_arg_expr(args: &[CallArg], index: usize) -> Option<ExprId> {
    match args.get(index) {
      Some(CallArg::Positional(id) | CallArg::Named { value: id, .. }) => Some(*id),
      _ => None,
    }
  }

  /// Binds `param` in the innermost scope (pushed by the caller) to
  /// the already-evaluated `value`: directly when it is a plain
  /// identifier and the parameter is immutable (reads stay reads),
  /// otherwise through a fresh temporary declared in `sink` first
  /// (evaluated exactly once, and mutable parameters keep a binding
  /// of their own to assign).
  fn bind_param_value(
    &mut self,
    param: &Param,
    value: Expression<'a>,
    span: Span,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let js = match &value {
      Expression::Identifier(reference) if !param.mutable => reference.name.as_str().to_owned(),
      _ => {
        let temp = self.fresh_temp();
        let kind = if param.mutable {
          VariableDeclarationKind::Let
        } else {
          VariableDeclarationKind::Const
        };
        sink.push(self.variable_statement(span, kind, &temp, Some(value)));
        temp
      },
    };
    if let Some(scope) = self.scopes.last_mut() {
      scope.js_names.insert(js.clone());
      scope.map.insert(param.name.clone(), js);
    }
  }

  /// The literal closure passed as argument 0 of an intrinsic
  /// combinator, when its body can be emitted inline in the branch
  /// that would have called it: simple identifier parameters only
  /// (no destructuring patterns), no construct tied to the closure
  /// as a function (`return`, `?`, `.await`, a loop-escaping
  /// `break`/`continue`), and evidence either unused or already in
  /// scope under the same variable the arrow would capture.
  fn combinator_closure(
    &self,
    args: &[CallArg],
    expected_params: usize,
    body: &Body,
  ) -> Option<(Vec<Param>, ExprId)> {
    let id = Self::call_arg_expr(args, 0)?;
    let Expr::Closure {
      params,
      body: inner,
      ..
    } = body.exprs.get(id.index())?
    else {
      return None;
    };
    if params.len() != expected_params || params.iter().any(|param| param.pattern.is_some()) {
      return None;
    }
    if (self.expr_needs_evidence(id) && self.evidence.is_none())
      || expr_escapes_enclosing_fn(body, *inner, 0, 0)
    {
      return None;
    }
    Some((params.clone(), *inner))
  }

  /// The body of `id` when it is a synthetic `$capture` closure (the
  /// `_` placeholder lift and `>>` compositions, ADR-0008) a call to
  /// it can inline: one immutable `$capture` parameter, and the same
  /// escaping-construct and evidence conditions as
  /// [`Self::combinator_closure`].
  fn synthetic_capture_body(&self, body: &Body, id: ExprId) -> Option<(Param, ExprId)> {
    let Expr::Closure {
      params,
      body: inner,
      ..
    } = body.exprs.get(id.index())?
    else {
      return None;
    };
    let [param] = params.as_slice() else {
      return None;
    };
    if param.name != "$capture" || param.pattern.is_some() || param.mutable {
      return None;
    }
    if (self.expr_needs_evidence(id) && self.evidence.is_none())
      || expr_escapes_enclosing_fn(body, *inner, 0, 0)
    {
      return None;
    }
    Some((param.clone(), *inner))
  }

  /// The default-value argument of `unwrapOr`. A literal (or a plain
  /// name, whose read is side-effect free) is lowered straight into
  /// the conditional that consumes it — no temporary for `0`; any
  /// other argument keeps the eager temporary of [`Self::arg_temp`],
  /// evaluated once before the branch.
  fn unwrap_default_expr(
    &mut self,
    args: &[CallArg],
    span: Span,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let Some(id) = Self::call_arg_expr(args, 0) else {
      return self.undefined_expr(span);
    };
    let expr = body.exprs.get(id.index());
    let negated_number = matches!(expr, Some(Expr::Unary { op: UnaryOp::Negate, arg })
      if matches!(body.exprs.get(arg.index()), Some(Expr::NumberLiteral(_))));
    let direct = negated_number
      || matches!(
        expr,
        Some(
          Expr::StringLiteral(_) | Expr::NumberLiteral(_) | Expr::BooleanLiteral(_) | Expr::Name(_)
        )
      );
    if direct {
      self.lower_expr(body, map, id, sink)
    } else {
      let temp = self.arg_temp(args, 0, span, body, map, sink);
      self.ident_expr(span, &temp)
    }
  }

  /// `recv.ok === want` for a `Result` receiver temporary.
  fn result_ok_test(&self, span: Span, recv: &str, want: bool) -> Expression<'a> {
    Expression::new_binary_expression(
      span,
      self.member_expr(span, self.ident_expr(span, recv), "ok"),
      BinaryOperator::StrictEquality,
      Expression::new_boolean_literal(span, want, &self.builder),
      &self.builder,
    )
  }

  /// `recv.<field>` for a `Result` receiver temporary.
  fn result_field(&self, span: Span, recv: &str, field: &str) -> Expression<'a> {
    self.member_expr(span, self.ident_expr(span, recv), field)
  }

  /// Pushes `if (test) { then } else { else }` (no `else` when the
  /// else statements are empty) into `sink`.
  fn push_if_else(
    &self,
    span: Span,
    test: Expression<'a>,
    then_sink: Vec<Statement<'a>>,
    else_sink: Vec<Statement<'a>>,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let alternate = (!else_sink.is_empty()).then(|| self.else_statement(span, else_sink));
    sink.push(Statement::new_if_statement(
      span,
      test,
      self.block_statement(span, then_sink),
      alternate,
      &self.builder,
    ));
  }

  /// `throw new Error(<message>)` for `unwrap`/`expect` (ADR-0013's
  /// panic shape, inline — no helper, ADR-0014).
  fn error_throw(&self, span: Span, message: Expression<'a>) -> Statement<'a> {
    self.throw_statement(span, NeverKind::Panic, Some(message))
  }

  /// Emits an intrinsic `Option`/`Result` method call (inference
  /// recorded it in `intrinsic_calls`) into `sink`, returning a
  /// temporary holding the result. The receiver is evaluated once
  /// into its own temporary; closures passed to the method are
  /// called directly in the branch that needs them.
  fn lower_intrinsic(
    &mut self,
    parts: IntrinsicParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let result = self.fresh_temp();
    sink.push(self.declare_temp(parts.span, &result));
    self.lower_intrinsic_to(parts, &result, body, map, sink);
    self.ident_expr(parts.span, &result)
  }

  /// `lower_intrinsic` writing straight to the caller's `target`.
  fn lower_intrinsic_to(
    &mut self,
    parts: IntrinsicParts<'_>,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let IntrinsicParts {
      id,
      object,
      name,
      args,
      span,
    } = parts;
    let is_result = self
      .intrinsic_calls
      .get(&id.0)
      .is_some_and(|call| call.is_result);
    let recv = self.fresh_temp();
    let recv_value = self.lower_expr(body, map, object, sink);
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &recv,
      Some(recv_value),
    ));
    let parts = IntrinsicParts {
      id,
      object,
      name,
      args,
      span,
    };
    if is_result {
      self.intrinsic_result_to(parts, &recv, target, body, map, sink);
    } else {
      self.intrinsic_option_to(parts, &recv, target, body, map, sink);
    }
  }

  /// The `Option<T>` intrinsic methods, emitted inline against the
  /// receiver temporary `recv` (the encoded `Option`, `null`-ish
  /// when `None`). Payloads decode per ADR-0015.
  #[allow(
    clippy::too_many_lines,
    reason = "one match arm per intrinsic method, each a branch or two"
  )]
  fn intrinsic_option_to(
    &mut self,
    parts: IntrinsicParts<'_>,
    recv: &str,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let IntrinsicParts {
      id,
      object,
      name,
      args,
      span,
    } = parts;
    let inner_ty = self
      .expr_types
      .get(&object.0)
      .and_then(togi_types::Type::option_inner)
      .unwrap_or_else(togi_types::Type::unknown);
    let is_none = |emitter: &Self| {
      Expression::new_binary_expression(
        span,
        emitter.ident_expr(span, recv),
        BinaryOperator::Equality,
        Expression::new_null_literal(span, &emitter.builder),
        &emitter.builder,
      )
    };
    let decode = |emitter: &Self| {
      emitter.decode_option_expr(span, &inner_ty, || emitter.ident_expr(span, recv))
    };
    let assign = |emitter: &Self, value: Expression<'a>| emitter.assign_to(span, target, value);
    match name {
      "isSome" => sink.push(assign(
        self,
        Expression::new_binary_expression(
          span,
          self.ident_expr(span, recv),
          BinaryOperator::Inequality,
          Expression::new_null_literal(span, &self.builder),
          &self.builder,
        ),
      )),
      "isNone" => sink.push(assign(self, is_none(self))),
      "unwrapOr" => {
        let default = self.unwrap_default_expr(args, span, body, map, sink);
        sink.push(assign(
          self,
          self.conditional_expr(span, is_none(self), default, decode(self)),
        ));
      },
      "unwrapOrElse" =>
        if let Some((_, inner)) = self.combinator_closure(args, 0, body) {
          let mut then_sink = Vec::new();
          self.emit_value_to(
            inner,
            ValueTarget::assign(target),
            body,
            map,
            &mut then_sink,
          );
          self.push_if_else(
            span,
            is_none(self),
            then_sink,
            vec![assign(self, decode(self))],
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            is_none(self),
            vec![assign(
              self,
              self.call_expr(span, self.ident_expr(span, &func), Vec::new()),
            )],
            vec![assign(self, decode(self))],
            sink,
          );
        },
      "map" => {
        let out_ty = self
          .expr_types
          .get(&id.0)
          .and_then(togi_types::Type::option_inner)
          .unwrap_or_else(togi_types::Type::unknown);
        if let Some((params, inner)) = self.combinator_closure(args, 1, body) {
          self.push_scope();
          let mut else_sink = Vec::new();
          self.bind_param_value(&params[0], decode(self), span, &mut else_sink);
          if out_ty.may_be_empty() {
            // The `Some` encoding may need the value more than
            // once, so it lands in a temporary first.
            let value_temp = self.fresh_temp();
            else_sink.push(self.declare_temp(span, &value_temp));
            self.emit_value_to(
              inner,
              ValueTarget::assign(&value_temp),
              body,
              map,
              &mut else_sink,
            );
            let value = self.encode_some_value(
              span,
              &out_ty,
              self.ident_expr(span, &value_temp),
              &mut else_sink,
            );
            else_sink.push(assign(self, value));
          } else {
            self.emit_value_to(
              inner,
              ValueTarget::assign(target),
              body,
              map,
              &mut else_sink,
            );
          }
          self.pop_scope();
          self.push_if_else(
            span,
            is_none(self),
            vec![assign(self, self.undefined_expr(span))],
            else_sink,
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          let call = self.call_expr(span, self.ident_expr(span, &func), vec![decode(self)]);
          let mut else_sink = Vec::new();
          let value = self.encode_some_value(span, &out_ty, call, &mut else_sink);
          else_sink.push(assign(self, value));
          self.push_if_else(
            span,
            is_none(self),
            vec![assign(self, self.undefined_expr(span))],
            else_sink,
            sink,
          );
        }
      },
      "andThen" =>
        if let Some((params, inner)) = self.combinator_closure(args, 1, body) {
          self.push_scope();
          let mut else_sink = Vec::new();
          self.bind_param_value(&params[0], decode(self), span, &mut else_sink);
          self.emit_value_to(
            inner,
            ValueTarget::assign(target),
            body,
            map,
            &mut else_sink,
          );
          self.pop_scope();
          self.push_if_else(
            span,
            is_none(self),
            vec![assign(self, self.undefined_expr(span))],
            else_sink,
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            is_none(self),
            vec![assign(self, self.undefined_expr(span))],
            vec![assign(
              self,
              self.call_expr(span, self.ident_expr(span, &func), vec![decode(self)]),
            )],
            sink,
          );
        },
      "orElse" =>
        if let Some((_, inner)) = self.combinator_closure(args, 0, body) {
          let mut then_sink = Vec::new();
          self.emit_value_to(
            inner,
            ValueTarget::assign(target),
            body,
            map,
            &mut then_sink,
          );
          self.push_if_else(
            span,
            is_none(self),
            then_sink,
            vec![assign(self, self.ident_expr(span, recv))],
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            is_none(self),
            vec![assign(
              self,
              self.call_expr(span, self.ident_expr(span, &func), Vec::new()),
            )],
            vec![assign(self, self.ident_expr(span, recv))],
            sink,
          );
        },
      "expect" => {
        let message = self.arg_temp(args, 0, span, body, map, sink);
        self.push_if_else(
          span,
          is_none(self),
          vec![self.error_throw(span, self.ident_expr(span, &message))],
          vec![assign(self, decode(self))],
          sink,
        );
      },
      "unwrap" => {
        let message = Expression::new_string_literal(
          span,
          self.alloc("called `Option::unwrap()` on a `None` value"),
          None,
          &self.builder,
        );
        self.push_if_else(
          span,
          is_none(self),
          vec![self.error_throw(span, message)],
          vec![assign(self, decode(self))],
          sink,
        );
      },
      "okOr" => {
        let error = self.arg_temp(args, 0, span, body, map, sink);
        self.push_if_else(
          span,
          is_none(self),
          vec![assign(
            self,
            self.make_object(span, vec![
              (
                "ok".to_owned(),
                Expression::new_boolean_literal(span, false, &self.builder),
              ),
              ("error".to_owned(), self.ident_expr(span, &error)),
            ]),
          )],
          vec![assign(
            self,
            self.make_object(span, vec![
              (
                "ok".to_owned(),
                Expression::new_boolean_literal(span, true, &self.builder),
              ),
              ("value".to_owned(), decode(self)),
            ]),
          )],
          sink,
        );
      },
      _ => sink.push(assign(self, decode(self))),
    }
  }

  /// The `Result<T, E>` intrinsic methods, emitted inline against
  /// the receiver temporary `recv` (always the `{ ok, … }` object).
  #[allow(
    clippy::too_many_lines,
    reason = "one match arm per intrinsic method, each a branch or two"
  )]
  fn intrinsic_result_to(
    &mut self,
    parts: IntrinsicParts<'_>,
    recv: &str,
    target: &str,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) {
    let IntrinsicParts {
      id,
      name,
      args,
      span,
      ..
    } = parts;
    let assign = |emitter: &Self, value: Expression<'a>| emitter.assign_to(span, target, value);
    let ok_object = |emitter: &Self, value: Expression<'a>| {
      emitter.make_object(span, vec![
        (
          "ok".to_owned(),
          Expression::new_boolean_literal(span, true, &emitter.builder),
        ),
        ("value".to_owned(), value),
      ])
    };
    let err_object = |emitter: &Self, value: Expression<'a>| {
      emitter.make_object(span, vec![
        (
          "ok".to_owned(),
          Expression::new_boolean_literal(span, false, &emitter.builder),
        ),
        ("error".to_owned(), value),
      ])
    };
    match name {
      "isOk" => sink.push(assign(self, self.result_ok_test(span, recv, true))),
      "isErr" => sink.push(assign(self, self.result_ok_test(span, recv, false))),
      "unwrapOr" => {
        let default = self.unwrap_default_expr(args, span, body, map, sink);
        sink.push(assign(
          self,
          self.conditional_expr(
            span,
            self.result_ok_test(span, recv, true),
            self.result_field(span, recv, "value"),
            default,
          ),
        ));
      },
      "unwrapOrElse" =>
        if let Some((params, inner)) = self.combinator_closure(args, 1, body) {
          self.push_scope();
          let mut else_sink = Vec::new();
          self.bind_param_value(
            &params[0],
            self.result_field(span, recv, "error"),
            span,
            &mut else_sink,
          );
          self.emit_value_to(
            inner,
            ValueTarget::assign(target),
            body,
            map,
            &mut else_sink,
          );
          self.pop_scope();
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(self, self.result_field(span, recv, "value"))],
            else_sink,
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(self, self.result_field(span, recv, "value"))],
            vec![assign(
              self,
              self.call_expr(span, self.ident_expr(span, &func), vec![
                self.result_field(span, recv, "error"),
              ]),
            )],
            sink,
          );
        },
      "map" =>
        if let Some((params, inner)) = self.combinator_closure(args, 1, body) {
          self.push_scope();
          let mut then_sink = Vec::new();
          self.bind_param_value(
            &params[0],
            self.result_field(span, recv, "value"),
            span,
            &mut then_sink,
          );
          let value_temp = self.fresh_temp();
          then_sink.push(self.declare_temp(span, &value_temp));
          self.emit_value_to(
            inner,
            ValueTarget::assign(&value_temp),
            body,
            map,
            &mut then_sink,
          );
          then_sink.push(assign(
            self,
            ok_object(self, self.ident_expr(span, &value_temp)),
          ));
          self.pop_scope();
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            then_sink,
            vec![assign(self, self.ident_expr(span, recv))],
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(
              self,
              ok_object(
                self,
                self.call_expr(span, self.ident_expr(span, &func), vec![
                  self.result_field(span, recv, "value"),
                ]),
              ),
            )],
            vec![assign(self, self.ident_expr(span, recv))],
            sink,
          );
        },
      "mapErr" =>
        if let Some((params, inner)) = self.combinator_closure(args, 1, body) {
          self.push_scope();
          let mut else_sink = Vec::new();
          self.bind_param_value(
            &params[0],
            self.result_field(span, recv, "error"),
            span,
            &mut else_sink,
          );
          let value_temp = self.fresh_temp();
          else_sink.push(self.declare_temp(span, &value_temp));
          self.emit_value_to(
            inner,
            ValueTarget::assign(&value_temp),
            body,
            map,
            &mut else_sink,
          );
          else_sink.push(assign(
            self,
            err_object(self, self.ident_expr(span, &value_temp)),
          ));
          self.pop_scope();
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(self, self.ident_expr(span, recv))],
            else_sink,
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(self, self.ident_expr(span, recv))],
            vec![assign(
              self,
              err_object(
                self,
                self.call_expr(span, self.ident_expr(span, &func), vec![
                  self.result_field(span, recv, "error"),
                ]),
              ),
            )],
            sink,
          );
        },
      "andThen" =>
        if let Some((params, inner)) = self.combinator_closure(args, 1, body) {
          self.push_scope();
          let mut then_sink = Vec::new();
          self.bind_param_value(
            &params[0],
            self.result_field(span, recv, "value"),
            span,
            &mut then_sink,
          );
          self.emit_value_to(
            inner,
            ValueTarget::assign(target),
            body,
            map,
            &mut then_sink,
          );
          self.pop_scope();
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            then_sink,
            vec![assign(self, self.ident_expr(span, recv))],
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(
              self,
              self.call_expr(span, self.ident_expr(span, &func), vec![
                self.result_field(span, recv, "value"),
              ]),
            )],
            vec![assign(self, self.ident_expr(span, recv))],
            sink,
          );
        },
      "orElse" =>
        if let Some((params, inner)) = self.combinator_closure(args, 1, body) {
          self.push_scope();
          let mut else_sink = Vec::new();
          self.bind_param_value(
            &params[0],
            self.result_field(span, recv, "error"),
            span,
            &mut else_sink,
          );
          self.emit_value_to(
            inner,
            ValueTarget::assign(target),
            body,
            map,
            &mut else_sink,
          );
          self.pop_scope();
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(self, self.ident_expr(span, recv))],
            else_sink,
            sink,
          );
        } else {
          let func = self.arg_temp(args, 0, span, body, map, sink);
          self.push_if_else(
            span,
            self.result_ok_test(span, recv, true),
            vec![assign(self, self.ident_expr(span, recv))],
            vec![assign(
              self,
              self.call_expr(span, self.ident_expr(span, &func), vec![
                self.result_field(span, recv, "error"),
              ]),
            )],
            sink,
          );
        },
      "expect" => {
        let message = self.arg_temp(args, 0, span, body, map, sink);
        self.push_if_else(
          span,
          self.result_ok_test(span, recv, true),
          vec![assign(self, self.result_field(span, recv, "value"))],
          vec![self.error_throw(span, self.ident_expr(span, &message))],
          sink,
        );
      },
      "unwrap" => {
        let message = Expression::new_string_literal(
          span,
          self.alloc("called `Result::unwrap()` on an `Err` value"),
          None,
          &self.builder,
        );
        self.push_if_else(
          span,
          self.result_ok_test(span, recv, true),
          vec![assign(self, self.result_field(span, recv, "value"))],
          vec![self.error_throw(span, message)],
          sink,
        );
      },
      "ok" | "err" => {
        let (field, want_ok) = if name == "ok" {
          ("value", true)
        } else {
          ("error", false)
        };
        let payload_ty = self
          .expr_types
          .get(&id.0)
          .and_then(togi_types::Type::option_inner)
          .unwrap_or_else(togi_types::Type::unknown);
        let encoded =
          self.encode_some_expr(span, &payload_ty, || self.result_field(span, recv, field));
        self.push_if_else(
          span,
          self.result_ok_test(span, recv, want_ok),
          vec![assign(self, encoded)],
          vec![assign(self, self.undefined_expr(span))],
          sink,
        );
      },
      _ => sink.push(assign(self, self.result_field(span, recv, "value"))),
    }
  }

  /// The payload type for which a built-in member call must wrap
  /// its payload in `Some` encoding (ADR-0015): `Map.get` with a
  /// possibly-empty value type, `Array.at`/`pop`/`find`/`findLast`
  /// with a possibly-empty element type. `None` (an ordinary
  /// JavaScript call suffices) otherwise.
  fn special_member_payload(&self, body: &Body, callee: ExprId) -> Option<togi_types::Type> {
    let Some(Expr::Member { object, name }) = body.exprs.get(callee.index()) else {
      return None;
    };
    let receiver_ty = self.expr_types.get(&object.0)?;
    let (payload, special) = match (name.as_str(), receiver_ty.data()) {
      ("get", togi_types::TypeData::Map(_, value)) => ((**value).clone(), value.may_be_empty()),
      ("at" | "pop" | "find" | "findLast", togi_types::TypeData::Array(elem)) =>
        ((**elem).clone(), elem.may_be_empty()),
      _ => return None,
    };
    special.then_some(payload)
  }

  /// Emits a `Map.get`/`Array.at`/`Array.pop` call whose payload
  /// type may be empty (see [`Self::special_member_payload`]):
  /// presence is tested (`Map.has`, a bounds check, a length
  /// check before the pop) so a present empty payload stays
  /// distinct from a missing one, and a present payload is
  /// `Some`-encoded (ADR-0015).
  #[allow(
    clippy::too_many_lines,
    reason = "one presence-checked arm per member (get/at/pop)"
  )]
  fn lower_special_option_member(
    &mut self,
    parts: SpecialParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Option<Expression<'a>> {
    let SpecialParts {
      object,
      name,
      args,
      span,
    } = parts;
    let receiver_ty = self.expr_types.get(&object.0)?.clone();
    let payload_ty = match (name, receiver_ty.data()) {
      ("get", togi_types::TypeData::Map(_, value)) => (**value).clone(),
      ("at" | "pop" | "find" | "findLast", togi_types::TypeData::Array(elem)) => (**elem).clone(),
      _ => return None,
    };
    let recv = self.fresh_temp();
    let recv_value = self.lower_expr(body, map, object, sink);
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &recv,
      Some(recv_value),
    ));
    let result = self.fresh_temp();
    sink.push(self.declare_temp(span, &result));
    let assign = |emitter: &Self, value: Expression<'a>| emitter.assign_to(span, &result, value);
    match name {
      "get" => {
        let key = self.arg_temp(args, 0, span, body, map, sink);
        let has = self.call_expr(
          span,
          self.member_expr(span, self.ident_expr(span, &recv), "has"),
          vec![self.ident_expr(span, &key)],
        );
        let payload = self.call_expr(
          span,
          self.member_expr(span, self.ident_expr(span, &recv), "get"),
          vec![self.ident_expr(span, &key)],
        );
        let mut then_sink = Vec::new();
        let encoded = self.encode_some_value(span, &payload_ty, payload, &mut then_sink);
        then_sink.push(assign(self, encoded));
        self.push_if_else(
          span,
          has,
          then_sink,
          vec![assign(self, self.undefined_expr(span))],
          sink,
        );
      },
      "at" => {
        let index = self.arg_temp(args, 0, span, body, map, sink);
        let normalized = self.fresh_temp();
        let length = |emitter: &Self| emitter.length_of(span, emitter.ident_expr(span, &recv));
        let index_expr = Expression::new_binary_expression(
          span,
          length(self),
          BinaryOperator::Addition,
          self.ident_expr(span, &index),
          &self.builder,
        );
        let adjusted = self.conditional_expr(
          span,
          Expression::new_binary_expression(
            span,
            self.ident_expr(span, &index),
            BinaryOperator::LessThan,
            self.lower_number(span, "0"),
            &self.builder,
          ),
          index_expr,
          self.ident_expr(span, &index),
        );
        sink.push(self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &normalized,
          Some(adjusted),
        ));
        let at_least_zero = Expression::new_binary_expression(
          span,
          self.ident_expr(span, &normalized),
          BinaryOperator::GreaterEqualThan,
          self.lower_number(span, "0"),
          &self.builder,
        );
        let in_bounds = Expression::new_binary_expression(
          span,
          self.ident_expr(span, &normalized),
          BinaryOperator::LessThan,
          length(self),
          &self.builder,
        );
        let payload = Expression::new_computed_member_expression(
          span,
          self.ident_expr(span, &recv),
          self.ident_expr(span, &normalized),
          false,
          &self.builder,
        );
        let mut then_sink = Vec::new();
        let encoded = self.encode_some_value(span, &payload_ty, payload, &mut then_sink);
        then_sink.push(assign(self, encoded));
        self.push_if_else(
          span,
          self.and_all(span, vec![at_least_zero, in_bounds]),
          then_sink,
          vec![assign(self, self.undefined_expr(span))],
          sink,
        );
      },
      "pop" => {
        let non_empty = Expression::new_binary_expression(
          span,
          self.length_of(span, self.ident_expr(span, &recv)),
          BinaryOperator::GreaterThan,
          self.lower_number(span, "0"),
          &self.builder,
        );
        let payload = self.call_expr(
          span,
          self.member_expr(span, self.ident_expr(span, &recv), "pop"),
          Vec::new(),
        );
        let mut then_sink = Vec::new();
        let encoded = self.encode_some_value(span, &payload_ty, payload, &mut then_sink);
        then_sink.push(assign(self, encoded));
        self.push_if_else(
          span,
          non_empty,
          then_sink,
          vec![assign(self, self.undefined_expr(span))],
          sink,
        );
      },
      "find" | "findLast" => {
        // A found empty element (`undefined`) must stay distinct
        // from no match, and re-checking with `findIndex` would
        // call the predicate twice: walk the array inline instead.
        // `findLast` walks the same loop backwards from the end.
        let from_end = name == "findLast";
        let func = self.arg_temp(args, 0, span, body, map, sink);
        let index = self.fresh_temp();
        let elem = self.fresh_temp();
        let start = if from_end {
          Expression::new_binary_expression(
            span,
            self.length_of(span, self.ident_expr(span, &recv)),
            BinaryOperator::Subtraction,
            self.lower_number(span, "1"),
            &self.builder,
          )
        } else {
          self.lower_number(span, "0")
        };
        let init = ForStatementInit::VariableDeclaration(self.variable_declaration_boxed(
          span,
          VariableDeclarationKind::Let,
          &index,
          Some(start),
        ));
        let test = if from_end {
          Expression::new_binary_expression(
            span,
            self.ident_expr(span, &index),
            BinaryOperator::GreaterEqualThan,
            self.lower_number(span, "0"),
            &self.builder,
          )
        } else {
          Expression::new_binary_expression(
            span,
            self.ident_expr(span, &index),
            BinaryOperator::LessThan,
            self.length_of(span, self.ident_expr(span, &recv)),
            &self.builder,
          )
        };
        let update_target = SimpleAssignmentTarget::AssignmentTargetIdentifier(
          IdentifierReference::boxed(span, self.ident(&index), &self.builder),
        );
        let update = Expression::new_update_expression(
          span,
          if from_end {
            UpdateOperator::Decrement
          } else {
            UpdateOperator::Increment
          },
          false,
          update_target,
          &self.builder,
        );
        let mut loop_sink = Vec::new();
        let element = Expression::new_computed_member_expression(
          span,
          self.ident_expr(span, &recv),
          self.ident_expr(span, &index),
          false,
          &self.builder,
        );
        loop_sink.push(self.variable_statement(
          span,
          VariableDeclarationKind::Const,
          &elem,
          Some(element),
        ));
        let matched = self.call_expr(span, self.ident_expr(span, &func), vec![
          self.ident_expr(span, &elem),
          self.ident_expr(span, &index),
          self.ident_expr(span, &recv),
        ]);
        let encoded = self.encode_some_expr(span, &payload_ty, || self.ident_expr(span, &elem));
        let mut then_sink = vec![assign(self, encoded)];
        then_sink.push(Statement::new_break_statement(span, None, &self.builder));
        loop_sink.push(Statement::new_if_statement(
          span,
          matched,
          self.block_statement(span, then_sink),
          None,
          &self.builder,
        ));
        sink.push(Statement::new_for_statement(
          span,
          Some(init),
          Some(test),
          Some(update),
          self.block_statement(span, loop_sink),
          &self.builder,
        ));
      },
      _ => return None,
    }
    Some(self.ident_expr(span, &result))
  }

  /// A method call: `Type$name(receiver, …)` for a dot call (the
  /// receiver is emitted first), and the same shape for a qualified
  /// call (whose first written argument is the receiver already).
  fn lower_method_call(
    &mut self,
    parts: MethodCallParts<'_>,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let MethodCallParts {
      callee_id,
      call,
      args,
      span,
    } = parts;
    let callee = self.method_fn_expr(span, &call.js_name, &call.module);
    let receiver = call
      .receiver
      .map(|object| self.lower_expr(body, map, object, sink));
    let mut arguments = self.lower_call_args(body, map, args, sink, receiver);
    self.append_evidence_argument(span, &mut arguments, self.callee_needs_evidence(callee_id));
    let call = Expression::new_call_expression(span, callee, None, arguments, false, &self.builder);
    self.delegate_if_gen(span, callee_id, call)
  }

  /// A method used as a value: a bound member (`shape.area`) is an
  /// arrow forwarding its arguments after the receiver,
  /// `(...theirs) => Type$name(shape, …)`; a qualified path
  /// (`Shape::area`) is the plain module-level function. When the
  /// method's row needs evidence (ADR-0007), the forwarding arrow
  /// also forwards the evidence in scope at this value — captured
  /// lexically where there is some, or taken as a trailing `$h`
  /// parameter where there is none — so a method value handed to
  /// JavaScript keeps its handlers (ADR-0016).
  fn bound_method_value(
    &mut self,
    span: Span,
    id: ExprId,
    value: &togi_types::MethodValue,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let needs_evidence = self.expr_needs_evidence(id);
    if value.receiver.is_none() && !(needs_evidence && self.evidence.is_some()) {
      return self.method_fn_expr(span, &value.js_name, &value.module);
    }
    let receiver = value
      .receiver
      .map(|object| self.lower_expr(body, map, object, sink));
    // A qualified value's function type still carries `self` first;
    // a bound receiver is already supplied, so only the explicit
    // parameters remain.
    let param_count = if value.receiver.is_none() {
      self
        .expr_types
        .get(&id.0)
        .map_or(value.arity, |ty| match ty.data() {
          togi_types::TypeData::Function { params, .. } => params.len(),
          _ => value.arity,
        })
    } else {
      value.arity
    };
    let mut names: Vec<String> = (0 .. param_count).map(|_| self.fresh_temp()).collect();
    let evidence_param =
      (needs_evidence && self.evidence.is_none()).then(|| self.evidence_name_after(None));
    if let Some(evidence) = &evidence_param {
      names.push(evidence.clone());
    }
    let formal = self.formal_params(&names, &[], span);
    let callee = self.method_fn_expr(span, &value.js_name, &value.module);
    let mut arguments = ArenaVec::new_in(&self.builder);
    if let Some(receiver) = receiver {
      arguments.push(Argument::from(receiver));
    }
    for name in &names {
      arguments.push(Argument::from(self.ident_expr(span, name)));
    }
    if needs_evidence && evidence_param.is_none() {
      let evidence = self.evidence_argument(span);
      arguments.push(Argument::from(evidence));
    }
    let call = Expression::new_call_expression(span, callee, None, arguments, false, &self.builder);
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(call),
      &self.builder,
    )
  }

  /// A call whose callee resolution classified as a constructor is a
  /// construction; anything else is a plain JavaScript call.
  /// Inlines an immediate call of a synthetic `$capture` closure
  /// (see [`Self::synthetic_capture_body`]) with one positional
  /// argument: the argument is evaluated once (into `sink`, or
  /// bound directly when it lowers to a plain identifier), then
  /// the closure body is lowered in its place. `None` — the
  /// ordinary call — for every other callee shape.
  fn try_inline_synthetic_call(
    &mut self,
    callee: ExprId,
    args: &[CallArg],
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Option<Expression<'a>> {
    let (param, inner) = self.synthetic_capture_body(body, callee)?;
    let [CallArg::Positional(arg)] = args else {
      return None;
    };
    let arg_span = span_of(map.expr_range(*arg));
    let value = self.lower_expr(body, map, *arg, sink);
    self.push_scope();
    self.bind_param_value(&param, value, arg_span, sink);
    let lowered = self.lower_expr(body, map, inner, sink);
    self.pop_scope();
    Some(lowered)
  }

  /// The `inspect` built-in used as a value (`let f = inspect`):
  /// a real callable arrow with the same formatting/throw as a
  /// direct `inspect(value, expected)` call, never `undefined`.
  #[allow(
    clippy::too_many_lines,
    reason = "formatting plus the conditional throw, in one place"
  )]
  fn inspect_value_expr(&self, span: Span) -> Expression<'a> {
    let formal = self.formal_params(&["value".to_owned(), "expected".to_owned()], &[], span);
    let is_object = Expression::new_binary_expression(
      span,
      Expression::new_unary_expression(
        span,
        UnaryOperator::Typeof,
        self.ident_expr(span, "value"),
        &self.builder,
      ),
      BinaryOperator::StrictEquality,
      Expression::new_string_literal(span, self.alloc("object"), None, &self.builder),
      &self.builder,
    );
    let not_null = Expression::new_binary_expression(
      span,
      self.ident_expr(span, "value"),
      BinaryOperator::StrictInequality,
      Expression::new_null_literal(span, &self.builder),
      &self.builder,
    );
    let formatted = self.conditional_expr(
      span,
      Expression::new_logical_expression(
        span,
        is_object,
        LogicalOperator::And,
        not_null,
        &self.builder,
      ),
      self.call_expr(
        span,
        self.member_expr(span, self.ident_expr(span, "JSON"), "stringify"),
        vec![self.ident_expr(span, "value")],
      ),
      self.call_expr(span, self.ident_expr(span, "String"), vec![
        self.ident_expr(span, "value"),
      ]),
    );
    let differs = Expression::new_binary_expression(
      span,
      self.ident_expr(span, "_actual"),
      BinaryOperator::StrictInequality,
      self.ident_expr(span, "expected"),
      &self.builder,
    );
    let message = Expression::new_binary_expression(
      span,
      Expression::new_binary_expression(
        span,
        Expression::new_string_literal(
          span,
          self.alloc("inspect failed: expected "),
          None,
          &self.builder,
        ),
        BinaryOperator::Addition,
        self.ident_expr(span, "expected"),
        &self.builder,
      ),
      BinaryOperator::Addition,
      Expression::new_binary_expression(
        span,
        Expression::new_string_literal(span, self.alloc(", got "), None, &self.builder),
        BinaryOperator::Addition,
        self.ident_expr(span, "_actual"),
        &self.builder,
      ),
      &self.builder,
    );
    let mut arguments = ArenaVec::new_in(&self.builder);
    arguments.push(Argument::from(message));
    let error = Expression::new_new_expression(
      span,
      self.ident_expr(span, "Error"),
      None,
      arguments,
      &self.builder,
    );
    let body = self.function_body_boxed(span, vec![
      self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        "_actual",
        Some(formatted),
      ),
      Statement::new_if_statement(
        span,
        differs,
        self.block_statement(span, vec![Statement::new_throw_statement(
          span,
          error,
          &self.builder,
        )]),
        None,
        &self.builder,
      ),
    ]);
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::FunctionBody(body),
      &self.builder,
    )
  }

  /// Emits an `inspect(value, expected)` call (ADR-0032) into
  /// `sink` as a conditional throw; returns whether `callee` was
  /// the built-in.
  #[allow(
    clippy::too_many_lines,
    reason = "formatting plus the conditional throw, in one place"
  )]
  fn emit_inspect_call(
    &mut self,
    span: Span,
    callee: ExprId,
    args: &[CallArg],
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> bool {
    if !matches!(
      self.expr_resolved.get(&callee.0),
      Some(ResolvedExpr::InspectBuiltin)
    ) {
      return false;
    }
    let mut positional = args.iter().filter_map(|arg| match arg {
      CallArg::Positional(value) => Some(*value),
      _ => None,
    });
    let value_id = positional.next();
    let expected_id = positional.next();
    if let (Some(value_id), Some(expected_id)) = (value_id, expected_id) {
      let value_temp = self.fresh_temp();
      let value_expr = self.lower_expr(body, map, value_id, sink);
      sink.push(self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &value_temp,
        Some(value_expr),
      ));
      let expected_temp = self.fresh_temp();
      let expected_expr = self.lower_expr(body, map, expected_id, sink);
      sink.push(self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &expected_temp,
        Some(expected_expr),
      ));
      let typeof_value = Expression::new_unary_expression(
        span,
        UnaryOperator::Typeof,
        self.ident_expr(span, &value_temp),
        &self.builder,
      );
      let is_object = Expression::new_binary_expression(
        span,
        typeof_value,
        BinaryOperator::StrictEquality,
        Expression::new_string_literal(span, self.alloc("object"), None, &self.builder),
        &self.builder,
      );
      let not_null = Expression::new_binary_expression(
        span,
        self.ident_expr(span, &value_temp),
        BinaryOperator::StrictInequality,
        Expression::new_null_literal(span, &self.builder),
        &self.builder,
      );
      let formatted = self.conditional_expr(
        span,
        Expression::new_logical_expression(
          span,
          is_object,
          LogicalOperator::And,
          not_null,
          &self.builder,
        ),
        self.call_expr(
          span,
          self.member_expr(span, self.ident_expr(span, "JSON"), "stringify"),
          vec![self.ident_expr(span, &value_temp)],
        ),
        self.call_expr(span, self.ident_expr(span, "String"), vec![
          self.ident_expr(span, &value_temp),
        ]),
      );
      let actual_temp = self.fresh_temp();
      sink.push(self.variable_statement(
        span,
        VariableDeclarationKind::Const,
        &actual_temp,
        Some(formatted),
      ));
      let differs = Expression::new_binary_expression(
        span,
        self.ident_expr(span, &actual_temp),
        BinaryOperator::StrictInequality,
        self.ident_expr(span, &expected_temp),
        &self.builder,
      );
      let message = Expression::new_binary_expression(
        span,
        Expression::new_binary_expression(
          span,
          Expression::new_string_literal(
            span,
            self.alloc("inspect failed: expected "),
            None,
            &self.builder,
          ),
          BinaryOperator::Addition,
          self.ident_expr(span, &expected_temp),
          &self.builder,
        ),
        BinaryOperator::Addition,
        Expression::new_binary_expression(
          span,
          Expression::new_string_literal(span, self.alloc(", got "), None, &self.builder),
          BinaryOperator::Addition,
          self.ident_expr(span, &actual_temp),
          &self.builder,
        ),
        &self.builder,
      );
      let mut arguments = ArenaVec::new_in(&self.builder);
      arguments.push(Argument::from(message));
      let error = Expression::new_new_expression(
        span,
        self.ident_expr(span, "Error"),
        None,
        arguments,
        &self.builder,
      );
      sink.push(Statement::new_if_statement(
        span,
        differs,
        self.block_statement(span, vec![Statement::new_throw_statement(
          span,
          error,
          &self.builder,
        )]),
        None,
        &self.builder,
      ));
    }
    true
  }

  /// The synthetic helper name for decoding `ty` inline (the
  /// built-in `decode::<T>(…)`), allocating the next free
  /// `_togi_decode` name on first use: one helper per distinct `T`.
  fn decode_helper_name(&mut self, ty: &togi_types::Type) -> String {
    if let Some((name, _)) = self.decode_helpers.iter().find(|(_, seen)| seen == ty) {
      return name.clone();
    }
    let mut suffix = 0_u32;
    let name = loop {
      let candidate = if suffix == 0 {
        "_togi_decode".to_owned()
      } else {
        format!("_togi_decode${suffix}")
      };
      if !self.all_user_names.contains(&candidate)
        && !self
          .decode_helpers
          .iter()
          .any(|(seen, _)| seen == &candidate)
      {
        break candidate;
      }
      suffix += 1;
    };
    self.decode_helpers.push((name.clone(), ty.clone()));
    name
  }

  /// Lowers a built-in `decode::<T>(raw)` call (ADR-0009) to a call
  /// of the synthetic helper for `T`; `None` for any other call.
  fn try_lower_decode_call(
    &mut self,
    id: ExprId,
    span: Span,
    args: &[CallArg],
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Option<Expression<'a>> {
    let ty = self.decode_calls.get(&id.0).cloned()?;
    let helper = self.decode_helper_name(&ty);
    let arguments = self.lower_call_args(body, map, args, sink, None);
    Some(Expression::new_call_expression(
      span,
      self.ident_expr(span, &helper),
      None,
      arguments,
      false,
      &self.builder,
    ))
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per call shape, mirroring the dispatch it feeds"
  )]
  fn lower_call_or_construct(
    &mut self,
    id: ExprId,
    callee: ExprId,
    args: &[CallArg],
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    // An immediate call of a synthetic `$capture` closure — the
    // `_.field` lift and every `>>` composition layer — inlines its
    // body with `$capture` bound to the (once-evaluated) argument,
    // so a chain like `_.score >> inc >> dbl` emits one flat
    // `dbl(inc($capture.score))` instead of nested immediately-
    // invoked closures. Non-synthetic callees (paths, identifiers,
    // user closures) keep the ordinary call.
    if let Some(value) = self.try_inline_synthetic_call(callee, args, body, map, sink) {
      return value;
    }
    // `panic(…)`/`unreachable(…)`: a throw statement into the sink, with
    // a placeholder value that statement contexts discard (the throw
    // never returns to it).
    if let Some(kind) = self.never_kind_of(callee) {
      let argument = args.iter().find_map(|arg| match arg {
        CallArg::Positional(value) => Some(*value),
        _ => None,
      });
      let argument = argument.map(|value| self.lower_expr(body, map, value, sink));
      sink.push(self.throw_statement(span, kind, argument));
      return self.undefined_expr(span);
    }
    // `inspect(value, expected)` (ADR-0032).
    if self.emit_inspect_call(span, callee, args, body, map, sink) {
      return self.undefined_expr(span);
    }
    // `Map::new(…)` / `Set::new(…)` construct the native collection
    // directly (when a user-defined `Map::new` exists, resolution
    // classified it as a method instead and it never reaches here).
    if let Some(ResolvedExpr::BuiltinNew(name)) = self.expr_resolved.get(&callee.0).cloned() {
      let arguments = self.lower_call_args(body, map, args, sink, None);
      return Expression::new_new_expression(
        span,
        self.ident_expr(span, &name),
        None,
        arguments,
        &self.builder,
      );
    }
    // The built-in `decode::<T>(raw)` (ADR-0009): a call to the
    // synthetic helper carrying `decode_expr`'s output for `T`.
    if let Some(expr) = self.try_lower_decode_call(id, span, args, body, map, sink) {
      return expr;
    }
    if let Some(target) = self.ctor_of_expr(callee).cloned() {
      self.lower_construct(
        ConstructParts {
          target: &target,
          args,
          span,
          call_id: Some(id),
        },
        body,
        map,
        sink,
      )
    } else if let Some(call) = self.method_calls.get(&id.0).cloned() {
      self.lower_method_call(
        MethodCallParts {
          callee_id: callee,
          call: &call,
          args,
          span,
        },
        body,
        map,
        sink,
      )
    } else if let Some(Expr::Member { object, name }) = body.exprs.get(callee.index()).cloned()
      && self.intrinsic_calls.contains_key(&id.0)
    {
      self.lower_intrinsic(
        IntrinsicParts {
          id,
          object,
          name: &name,
          args,
          span,
        },
        body,
        map,
        sink,
      )
    } else if let Some(Expr::Member { object, name }) = body.exprs.get(callee.index()).cloned()
      && self.special_member_payload(body, callee).is_some()
    {
      self
        .lower_special_option_member(
          SpecialParts {
            object,
            name: &name,
            args,
            span,
          },
          body,
          map,
          sink,
        )
        .expect("special member checked above")
    } else {
      // A `ctl` operation performed in generator context yields its
      // tagged request instead of calling through the evidence
      // object (ADR-0016).
      if self.in_gen
        && let Some(ResolvedExpr::Operation(target)) = self.expr_resolved.get(&callee.0).cloned()
        && target.ctl
      {
        return self.ctl_request_expr(span, &target, args, body, map, sink);
      }
      let saved_callee = self.callee.replace(callee);
      let lowered_callee = self.lower_expr(body, map, callee, sink);
      self.callee = saved_callee;
      let mut arguments = self.lower_call_args(body, map, args, sink, None);
      self.append_evidence_argument(span, &mut arguments, self.callee_needs_evidence(callee));
      let call = Expression::new_call_expression(
        span,
        lowered_callee,
        None,
        arguments,
        false,
        &self.builder,
      );
      self.delegate_if_gen(span, callee, call)
    }
  }

  /// The access-path expression for `name` while a guard folds into
  /// its arm condition (see `guard_paths`), unless a binding pushed
  /// since the guard started shadows the name.
  fn guard_path_expr(&self, span: Span, name: &str) -> Option<Expression<'a>> {
    let (base, path) = self.guard_paths.get(name)?;
    if self
      .scopes
      .iter()
      .skip(self.guard_depth)
      .any(|scope| scope.map.contains_key(name))
    {
      return None;
    }
    Some(self.path_expr(span, base, path))
  }

  /// A bare name: an effect operation (`log` — the handler function
  /// in the evidence object), a constructor value, a
  /// `panic`/`unreachable` throw, an ordinary (possibly renamed)
  /// reference, or — inside a folding guard — the pattern binding's
  /// access path.
  fn lower_name_expr(
    &mut self,
    span: Span,
    id: ExprId,
    name: &str,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    if let Some(ResolvedExpr::Operation(target)) = self.expr_resolved.get(&id.0).cloned() {
      return self.operation_expr(span, id, &target);
    }
    if let Some(kind) = self.never_kind_of(id) {
      sink.push(self.throw_statement(span, kind, None));
      return self.undefined_expr(span);
    }
    if matches!(
      self.expr_resolved.get(&id.0),
      Some(ResolvedExpr::InspectBuiltin)
    ) {
      return self.inspect_value_expr(span);
    }
    if self.ctor_of_expr(id).is_none()
      && let Some(path_expr) = self.guard_path_expr(span, name)
    {
      return path_expr;
    }
    if let Some(target) = self.ctor_of_expr(id).cloned() {
      return self.ctor_value(span, &target, Some(id));
    }
    let js = self.lookup(name);
    let value = self.ident_expr(span, &js);
    self.evidence_bound_value(span, id, value)
  }

  /// A function used as a value (not called here) whose row needs
  /// evidence, where evidence is in scope: a forwarding arrow over its
  /// declared parameters that appends the evidence,
  /// `(a, b) => f(a, b, $h)`, so a function handed to JavaScript keeps
  /// its handlers (ADR-0016) and `[].map(f)`'s extra index argument
  /// never lands in the evidence slot. Otherwise the value unchanged.
  fn evidence_bound_value(
    &mut self,
    span: Span,
    id: ExprId,
    value: Expression<'a>,
  ) -> Expression<'a> {
    if self.callee == Some(id) || self.evidence.is_none() || !self.expr_needs_evidence(id) {
      return value;
    }
    self.evidence_forwarding_arrow(span, id, value)
  }

  /// `(a, …) => value(a, …, $evidence)` for the function type of
  /// `id`: the forwarding arrow [`Self::evidence_bound_value`]
  /// builds, shared with JSX component tags (whose runtime caller
  /// supplies no evidence of its own). The value unchanged when
  /// `id`'s type names no parameter count.
  fn evidence_forwarding_arrow(
    &mut self,
    span: Span,
    id: ExprId,
    value: Expression<'a>,
  ) -> Expression<'a> {
    let Some(param_count) = self.expr_types.get(&id.0).and_then(|ty| match ty.data() {
      togi_types::TypeData::Function { params, .. } => Some(params.len()),
      _ => None,
    }) else {
      return value;
    };
    let names: Vec<String> = (0 .. param_count).map(|_| self.fresh_temp()).collect();
    let formal = self.formal_params(&names, &[], span);
    let mut arguments = ArenaVec::new_in(&self.builder);
    for name in &names {
      arguments.push(Argument::from(self.ident_expr(span, name)));
    }
    let evidence = self.evidence_argument(span);
    arguments.push(Argument::from(evidence));
    let call = Expression::new_call_expression(span, value, None, arguments, false, &self.builder);
    Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(call),
      &self.builder,
    )
  }

  /// A `Never` expression in value position: emit its statement into the
  /// sink (flattening, like `if`/`match`) and yield a placeholder
  /// `undefined` that can never be observed, because the statement leaves
  /// the function or loop — or throws — first.
  fn lower_never_expr(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::Return(value) => {
        let argument = value.map(|value| self.lower_expr(body, map, value, sink));
        self.emit_return_into(span, argument, body, map, sink);
        self.undefined_expr(span)
      },
      Expr::Break => {
        sink.push(Statement::new_break_statement(span, None, &self.builder));
        self.undefined_expr(span)
      },
      Expr::Continue => {
        sink.push(Statement::new_continue_statement(span, None, &self.builder));
        self.undefined_expr(span)
      },
      _ => self.undefined_expr(span),
    }
  }

  /// A range as a value (`0..5`, `1..=4`): the inline array-building
  /// expression `Array.from({ length: Math.max(0, end - start) },
  /// (_, i) => start + i)` (with `+ 1` in the length when inclusive)
  /// — pure JavaScript, no runtime helper, so `.map`/`.filter`/`|>`
  /// chain straight off it. The arrow's parameters are fresh
  /// temporaries so a user binding named `i` in `start` is never
  /// shadowed by them.
  #[allow(
    clippy::too_many_arguments,
    reason = "span plus bounds and the lowering context, like the other lower_* helpers"
  )]
  fn lower_range_value(
    &mut self,
    span: Span,
    start: ExprId,
    end: ExprId,
    inclusive: bool,
    body: &Body,
    map: &BodySourceMap,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    // Bind both bounds to fresh temporaries first, so a
    // side-effecting bound (`next()..5`) is evaluated exactly once,
    // in source order, instead of once per produced element.
    let start_temp = self.fresh_temp();
    let start_value = self.lower_expr(body, map, start, sink);
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &start_temp,
      Some(start_value),
    ));
    let end_temp = self.fresh_temp();
    let end_value = self.lower_expr(body, map, end, sink);
    sink.push(self.variable_statement(
      span,
      VariableDeclarationKind::Const,
      &end_temp,
      Some(end_value),
    ));
    let start_expr = self.ident_expr(span, &start_temp);
    let end_expr = self.ident_expr(span, &end_temp);
    let mut length = Expression::new_binary_expression(
      span,
      end_expr,
      BinaryOperator::Subtraction,
      start_expr,
      &self.builder,
    );
    if inclusive {
      length = Expression::new_binary_expression(
        span,
        length,
        BinaryOperator::Addition,
        self.lower_number(span, "1"),
        &self.builder,
      );
    }
    let max_callee = self.member_expr(span, self.ident_expr(span, "Math"), "max");
    let max_call = self.call_expr(span, max_callee, vec![self.lower_number(span, "0"), length]);
    let mut properties = ArenaVec::new_in(&self.builder);
    properties.push(self.field_property(span, "length", max_call));
    let length_object = Expression::new_object_expression(span, properties, &self.builder);
    let element_start = self.ident_expr(span, &start_temp);
    let unused = self.fresh_temp();
    let index = self.fresh_temp();
    let formal = self.formal_params(&[unused, index.clone()], &[], span);
    let element = Expression::new_binary_expression(
      span,
      element_start,
      BinaryOperator::Addition,
      self.ident_expr(span, &index),
      &self.builder,
    );
    let arrow = Expression::new_arrow_function_expression(
      span,
      false,
      None,
      formal,
      None,
      ArrowFunctionBody::from(element),
      &self.builder,
    );
    let from_callee = self.member_expr(span, self.ident_expr(span, "Array"), "from");
    self.call_expr(span, from_callee, vec![length_object, arrow])
  }

  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expression kind lowering into the sink"
  )]
  fn lower_expr(
    &mut self,
    body: &Body,
    map: &BodySourceMap,
    id: ExprId,
    sink: &mut Vec<Statement<'a>>,
  ) -> Expression<'a> {
    let span = span_of(map.expr_range(id));
    match body.expr(id).clone() {
      Expr::Name(name) => self.lower_name_expr(span, id, &name, sink),
      Expr::Return(_) | Expr::Break | Expr::Continue => self.lower_never_expr(body, map, id, sink),
      Expr::Path(_) => match self.expr_resolved.get(&id.0).cloned() {
        Some(ResolvedExpr::Constructor(target)) => self.ctor_value(span, &target, Some(id)),
        Some(ResolvedExpr::Number(name)) => self.ident_expr(span, &name),
        // A qualified method value (`Shape::area`) is the plain
        // module-level function — or, when its row needs evidence
        // and evidence is in scope here, a forwarding arrow that
        // captures it (see `bound_method_value`).
        Some(ResolvedExpr::Method(target)) => {
          if let Some(value) = self.method_values.get(&id.0).cloned() {
            self.bound_method_value(span, id, &value, body, map, sink)
          } else {
            self.method_fn_expr(span, &target.js_name, &target.module)
          }
        },
        // A qualified operation (`Log::log`): the handler function
        // in the evidence object.
        Some(ResolvedExpr::Operation(target)) => self.operation_expr(span, id, &target),
        // A derived associated function (`User::encode`): the
        // synthesized `Type$encode` function (ADR-0009).
        Some(ResolvedExpr::Derived(target)) =>
          self.method_fn_expr(span, &target.js_name(), &target.module),
        // The `inspect` built-in as a value: a real callable arrow
        // (ADR-0032) — `let f = inspect` must never be `undefined`.
        Some(ResolvedExpr::InspectBuiltin) => self.inspect_value_expr(span),
        // `Map::new` / `Set::new` as a value: `() => new Map()`.
        Some(ResolvedExpr::BuiltinNew(name)) => {
          let new_expr = Expression::new_new_expression(
            span,
            self.ident_expr(span, &name),
            None,
            ArenaVec::new_in(&self.builder),
            &self.builder,
          );
          let formal = self.formal_params(&[], &[], span);
          Expression::new_arrow_function_expression(
            span,
            false,
            None,
            formal,
            None,
            ArrowFunctionBody::from(new_expr),
            &self.builder,
          )
        },
        // Unclassified paths (and `Never`, which never applies to a `::`
        // path) carry a diagnostic; emission never runs.
        Some(ResolvedExpr::Never(_)) | None => Expression::new_null_literal(span, &self.builder),
      },
      Expr::StringLiteral(value) =>
        Expression::new_string_literal(span, self.alloc(&value), None, &self.builder),
      Expr::BooleanLiteral(value) => Expression::new_boolean_literal(span, value, &self.builder),
      Expr::NumberLiteral(raw) => self.lower_number(span, &raw),
      Expr::Member { object, name } => {
        if let Some(target) = self.ctor_of_expr(id).cloned() {
          return self.ctor_value(span, &target, Some(id));
        }
        // A member that resolution classified as an effect operation
        // (`ns::Log::log` written with a member chain): the handler
        // function in the evidence object, never a plain member read.
        if let Some(ResolvedExpr::Operation(target)) = self.expr_resolved.get(&id.0).cloned() {
          return self.operation_expr(span, id, &target);
        }
        if let Some(value) = self.method_values.get(&id.0).cloned() {
          return self.bound_method_value(span, id, &value, body, map, sink);
        }
        let object_expr = self.lower_expr(body, map, object, sink);
        let property = IdentifierName::new(span, self.ident(&name), &self.builder);
        Expression::new_static_member_expression(span, object_expr, property, false, &self.builder)
      },
      Expr::Index { object, index } => {
        let object = self.lower_expr(body, map, object, sink);
        let index = self.lower_expr(body, map, index, sink);
        Expression::new_computed_member_expression(span, object, index, false, &self.builder)
      },
      Expr::Call { callee, args, .. } =>
        self.lower_call_or_construct(id, callee, &args, body, map, sink),
      Expr::Match { .. } => {
        let temp = self.fresh_temp();
        sink.push(self.declare_temp(span, &temp));
        self.assign_expr_to(id, &temp, body, map, sink);
        self.ident_expr(span, &temp)
      },
      Expr::Try(argument) => self.lower_try(argument, span, body, map, sink),
      // A `handle` in expression position flattens like a block:
      // its block writes a temporary, which is the value here.
      Expr::Handle { expr, clauses } => {
        let temp = self.fresh_temp();
        sink.push(self.declare_temp(span, &temp));
        let target = ValueTarget::assign(&temp);
        self.lower_handle_to(
          HandleParts {
            id,
            expr,
            clauses: &clauses,
            target: &target,
          },
          body,
          map,
          sink,
        );
        self.ident_expr(span, &temp)
      },
      Expr::Propagate(argument) => self.lower_propagate(id, argument, span, body, map, sink),
      Expr::Await(argument) => self.lower_await(argument, span, body, map, sink),
      Expr::New { callee, args } => {
        let callee = self.lower_expr(body, map, callee, sink);
        let arguments = self.lower_args(body, map, &args, sink, None);
        Expression::new_new_expression(span, callee, None, arguments, &self.builder)
      },
      Expr::Pipe { left, right } => self.lower_pipe_expr(left, right, span, body, map, sink),
      Expr::Binary { .. } => self.lower_binary_expr(id, span, body, map, sink),
      Expr::Unary { op, arg } => {
        let arg = self.lower_expr(body, map, arg, sink);
        Expression::new_unary_expression(span, unary_operator(op), arg, &self.builder)
      },
      // A spread outside an array/call/record member lowers to its argument.
      Expr::Spread(argument) => self.lower_expr(body, map, argument, sink),
      Expr::Array(elements) => self.lower_array_like(&elements, false, span, body, map, sink),
      Expr::Tuple(elements) => self.lower_array_like(&elements, true, span, body, map, sink),
      Expr::Record { fields } => self.lower_record_expr(&fields, span, body, map, sink),
      Expr::Jsx { .. } => self.lower_jsx_expr(body, map, id, sink),
      Expr::Template { quasis, exprs } =>
        self.lower_template_expr(&quasis, &exprs, span, body, map, sink),
      Expr::Closure {
        params,
        body: inner,
        ..
      } => self.lower_closure(body, map, id, &params, inner),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => self.lower_if_expr(
        id,
        IfParts {
          condition,
          then_branch,
          else_branch,
          span,
        },
        body,
        map,
        sink,
      ),
      Expr::Unsafe(block) => {
        let temp = self.fresh_temp();
        sink.push(self.declare_temp(span, &temp));
        self.push_inline_scope();
        self.emit_block_contents(body, map, block, sink, ValueTarget::assign(&temp));
        self.pop_scope();
        self.ident_expr(span, &temp)
      },
      Expr::Block { .. } => {
        let temp = self.fresh_temp();
        sink.push(self.declare_temp(span, &temp));
        self.push_inline_scope();
        self.emit_block_contents(body, map, id, sink, ValueTarget::assign(&temp));
        self.pop_scope();
        self.ident_expr(span, &temp)
      },
      // A range as a value builds its array inline (see
      // `lower_range_value`); `for` ranges lower to counting loops
      // elsewhere and never reach expression emission.
      Expr::Range {
        start,
        end,
        inclusive,
      } => self.lower_range_value(span, start, end, inclusive, body, map, sink),
      Expr::Unsupported { .. } => Expression::new_null_literal(span, &self.builder),
    }
  }

  fn lower_number(&self, span: Span, raw: &str) -> Expression<'a> {
    if let Some(digits) = raw.strip_suffix('n') {
      // oxc prints a BigInt's `value` verbatim plus `n`, so the raw
      // digits (prefix and separators included) go in `value`.
      return Expression::new_big_int_literal(
        span,
        self.alloc(digits),
        Some(self.alloc(raw).into()),
        &self.builder,
      );
    }
    Expression::new_numeric_literal(
      span,
      number_value(raw),
      Some(self.alloc(raw).into()),
      &self.builder,
    )
  }
}

const fn binary_operator(op: BinaryOp) -> BinaryOperator {
  match op {
    BinaryOp::Subtract => BinaryOperator::Subtraction,
    BinaryOp::Multiply => BinaryOperator::Multiplication,
    BinaryOp::Power => BinaryOperator::Exponential,
    BinaryOp::Divide => BinaryOperator::Division,
    BinaryOp::Remainder => BinaryOperator::Remainder,
    BinaryOp::LessThan => BinaryOperator::LessThan,
    BinaryOp::GreaterThan => BinaryOperator::GreaterThan,
    BinaryOp::LessOrEqual => BinaryOperator::LessEqualThan,
    BinaryOp::GreaterOrEqual => BinaryOperator::GreaterEqualThan,
    // Equality is handled by `lower_equality`; logical operators by
    // `LogicalExpression`. Keep the mapping total for both.
    BinaryOp::Equal => BinaryOperator::StrictEquality,
    BinaryOp::NotEqual => BinaryOperator::StrictInequality,
    BinaryOp::Add | BinaryOp::And | BinaryOp::Or => BinaryOperator::Addition,
  }
}

/// `=` or the compound form of an arithmetic operator (`+=`, …). JavaScript's
/// compound assignment evaluates the target once, as togi's does.
const fn assignment_operator(operator: Option<BinaryOp>) -> AssignmentOperator {
  match operator {
    Some(BinaryOp::Add) => AssignmentOperator::Addition,
    Some(BinaryOp::Subtract) => AssignmentOperator::Subtraction,
    Some(BinaryOp::Multiply) => AssignmentOperator::Multiplication,
    Some(BinaryOp::Divide) => AssignmentOperator::Division,
    Some(BinaryOp::Remainder) => AssignmentOperator::Remainder,
    _ => AssignmentOperator::Assign,
  }
}

const fn unary_operator(op: UnaryOp) -> UnaryOperator {
  match op {
    UnaryOp::Negate => UnaryOperator::UnaryNegation,
    UnaryOp::Plus => UnaryOperator::UnaryPlus,
    UnaryOp::Not => UnaryOperator::LogicalNot,
  }
}

/// The value of a JavaScript number literal (decimal, exponent, `0x`, `0o`,
/// `0b`, `_` separators). Prefixed literals accumulate in `f64`, rounding as
/// JavaScript does for values beyond 2^53.
fn number_value(raw: &str) -> f64 {
  let cleaned: String = raw.chars().filter(|c| *c != '_').collect();
  for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
    let digits = cleaned
      .strip_prefix(prefix)
      .or_else(|| cleaned.strip_prefix(&prefix.to_uppercase()));
    if let Some(digits) = digits {
      return digits
        .chars()
        .filter_map(|c| c.to_digit(radix))
        .fold(0.0, |acc, digit| {
          acc.mul_add(f64::from(radix), f64::from(digit))
        });
    }
  }
  cleaned.parse::<f64>().unwrap_or(f64::NAN)
}

fn is_valid_ident(name: &str) -> bool {
  let mut chars = name.chars();
  match chars.next() {
    Some(first) if first.is_alphabetic() || first == '_' || first == '$' => {},
    _ => return false,
  }
  chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

fn span_of(range: TextRange) -> Span {
  Span::new(u32::from(range.start()), u32::from(range.end()))
}

/// Crate name.
pub const NAME: &str = "togi_codegen";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

#[cfg(test)]
mod tests {
  use super::{is_valid_ident, name};

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_codegen");
  }

  #[test]
  fn identifiers_are_checked() {
    assert!(is_valid_ident("canvas"));
    assert!(is_valid_ident("_t0"));
    assert!(is_valid_ident("x$1"));
    assert!(!is_valid_ident("Content-Type"));
    assert!(!is_valid_ident(""));
    assert!(!is_valid_ident("1x"));
  }
}

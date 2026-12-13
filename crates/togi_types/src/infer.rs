//! First body inference (ticket 01).
//!
//! Covers literals, `let` annotations, calls to togi functions with
//! annotated signatures, and returns — reporting `togi/type-mismatch`.
//! Everything richer (operators beyond the basic
//! numeric/string rules, `match` arms, closures as values, member calls,
//! `?` by type, exhaustiveness) is deliberately permissive this round:
//! an unhandled shape synthesizes `Extern` or a fresh variable, so the
//! stopgap code keeps compiling exactly as before and later tickets
//! tighten one construct at a time. `Extern` is assignable to and from
//! everything (the interim JavaScript hole); `Unknown` accepts any
//! argument but fits nothing else (ADR-0004).
//!
//! `infer_body` is position-free like the signature queries: it returns
//! pruned types plus [`TypeIssue`]s keyed by arena IDs, and the rangeful
//! queries below map issues onto CST ranges. Editing a body therefore
//! re-checks only that body, and editing a comment backdates both.

use std::{
  collections::{BTreeMap, BTreeSet},
  fmt::Write as _,
};

use togi_db::{
  Db,
  Diagnostic,
  EXCESS_FIELD_CODE,
  INT_EXPECTED_CODE,
  Package,
  SourceFile,
  TYPE_MISMATCH_CODE,
};
use togi_hir::{
  BinaryOp,
  Body,
  CallArg,
  ConstructorKind,
  ConstructorTarget,
  Expr,
  ExprId,
  ForIterable,
  IfCondition,
  Item,
  ItemId,
  ModuleItemTree,
  Pattern,
  PatternId,
  RecordField,
  ResolvedExpr,
  ResolvedPattern,
  Statement,
  TypeId as HirTypeId,
  UnaryOp,
};
use togi_syntax::{TextRange, TextSize};

use crate::{
  signatures::{
    DeclOrigin,
    FieldSig,
    IssueAt,
    LowerCtx,
    TypeIssue,
    body_generics,
    decl_key_of,
    enum_variants,
    item_signature,
    local_decl,
    resolve_decl_for_path,
    struct_fields,
  },
  ty::{RowTail, Type, TypeData},
};

const MAX_DEPTH: usize = 256;

/// The pruned type of one binding (a `let`/pattern/parameter name).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BindingType {
  /// The bound name.
  pub name: String,
  /// Its inferred (pruned) type.
  pub ty: Type,
  /// The pattern that bound it.
  pub pattern: PatternId,
}

/// The result of inferring one body: pruned types for every expression
/// and pattern (arena order), every binding, the return type, and the
/// issues found. Position-free (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct BodyTypes {
  /// `(expression, pruned type)` in arena order.
  pub expr_types: Vec<(ExprId, Type)>,
  /// `(pattern, subject type)` in arena order.
  pub pattern_types: Vec<(PatternId, Type)>,
  /// Every name bound by a pattern, in binding order.
  pub bindings: Vec<BindingType>,
  /// The function's return type: the annotation when written, else the
  /// inferred tail/`return` type. `None` for non-function items.
  pub return_type: Option<Type>,
  /// Inference problems, in discovery order.
  pub issues: Vec<TypeIssue>,
}

impl BodyTypes {
  /// The inferred type of `id`, if recorded.
  #[must_use]
  pub fn expr_type(&self, id: ExprId) -> Option<&Type> {
    self
      .expr_types
      .iter()
      .find(|(expr, _)| *expr == id)
      .map(|(_, ty)| ty)
  }

  /// The subject type `id` was checked against, if recorded.
  #[must_use]
  pub fn pattern_type(&self, id: PatternId) -> Option<&Type> {
    self
      .pattern_types
      .iter()
      .find(|(pattern, _)| *pattern == id)
      .map(|(_, ty)| ty)
  }
}

/// Infers one item's body. See the module docs for this round's scope.
#[salsa::tracked(returns(clone))]
pub fn infer_body(db: &dyn Db, package: Package, file: SourceFile, item: ItemId) -> BodyTypes {
  let body = togi_hir::function_body(db, file, item);
  let mut checker = Checker::new(db, package, file, item, &body);
  checker.run()
}

/// The signature diagnostics of one item (missing annotations, cyclic
/// aliases), with CST ranges.
#[salsa::tracked(returns(clone), no_eq)]
pub fn signature_diagnostics(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> Vec<Diagnostic> {
  let with = togi_hir::module_item_tree_with_source_map(db, file);
  let Some(item_map) = with.source_map.items.get(item.index()) else {
    return Vec::new();
  };
  let issues = match with.tree.items.get(item.index()) {
    Some(Item::Function(_)) => item_signature(db, package, file, item).issues,
    Some(Item::Struct(_)) => struct_fields(db, package, file, item).issues,
    Some(Item::Enum(_)) => enum_variants(db, package, file, item).issues,
    Some(Item::TypeAlias(_)) =>
      crate::signatures::type_alias_target(db, package, file, item).issues,
    _ => Vec::new(),
  };
  let mut diagnostics: Vec<Diagnostic> = issues
    .iter()
    .map(|issue| {
      let range = match issue.at {
        IssueAt::Param(index) => item_map
          .params
          .get(index as usize)
          .copied()
          .unwrap_or(item_map.range),
        _ => item_map.name.unwrap_or(item_map.range),
      };
      Diagnostic::new(issue.code.clone(), issue.message.clone(), range)
    })
    .collect();
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

/// The body-inference diagnostics of one item, with CST ranges.
#[salsa::tracked(returns(clone), no_eq)]
pub fn infer_body_diagnostics(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> Vec<Diagnostic> {
  let types = infer_body(db, package, file, item);
  if types.issues.is_empty() {
    return Vec::new();
  }
  let with = togi_hir::function_body_with_source_map(db, file, item);
  let map = &with.source_map;
  let empty = TextRange::empty(TextSize::from(0));
  let mut diagnostics: Vec<Diagnostic> = types
    .issues
    .iter()
    .map(|issue| {
      let range = match issue.at {
        IssueAt::Expr(id) => map.expr_ranges.get(id.index()).copied().unwrap_or(empty),
        IssueAt::Pattern(id) => map.pattern_ranges.get(id.index()).copied().unwrap_or(empty),
        IssueAt::BodyType(id) => map.type_ranges.get(id.index()).copied().unwrap_or(empty),
        IssueAt::Param(index) => map
          .param_ranges
          .get(index as usize)
          .copied()
          .unwrap_or(empty),
        IssueAt::ClosureParam { expr, .. } =>
          map.expr_ranges.get(expr.index()).copied().unwrap_or(empty),
        IssueAt::Item => map.expr_ranges.first().copied().unwrap_or(empty),
      };
      Diagnostic::new(issue.code.clone(), issue.message.clone(), range)
    })
    .collect();
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

/// Every type diagnostic of a module (signatures and bodies), in source
/// order.
#[salsa::tracked(returns(clone), no_eq)]
pub fn module_type_diagnostics(db: &dyn Db, package: Package, file: SourceFile) -> Vec<Diagnostic> {
  let tree = togi_hir::module_item_tree(db, file);
  let mut diagnostics = Vec::new();
  for item in &tree.items {
    diagnostics.extend(signature_diagnostics(db, package, file, item.id()));
    diagnostics.extend(infer_body_diagnostics(db, package, file, item.id()));
  }
  // Cascade reduction, as in `togi_hir::module_diagnostics`: a type
  // diagnostic inside an item whose parse failed repeats the syntax
  // error in other words — suppress it (the syntax diagnostic stands).
  let parsed = togi_db::parse(db, file);
  if !parsed.diagnostics().is_empty() {
    let with = togi_hir::module_item_tree_with_source_map(db, file);
    let syntax_ranges: Vec<TextRange> = parsed
      .diagnostics()
      .iter()
      .filter_map(Diagnostic::range)
      .collect();
    let overlaps = |a: TextRange, b: TextRange| a.start() <= b.end() && b.start() <= a.end();
    let suppressed: Vec<TextRange> = with
      .source_map
      .items
      .iter()
      .map(|item| item.range)
      .filter(|range| syntax_ranges.iter().any(|syntax| overlaps(*range, *syntax)))
      .collect();
    if !suppressed.is_empty() {
      diagnostics.retain(|diagnostic| {
        diagnostic.range().is_none_or(|range| {
          !suppressed
            .iter()
            .any(|suppressed| overlaps(range, *suppressed))
        })
      });
    }
  }
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

/// Every diagnostic of a module, from every stage, in source order:
/// `togi_hir::module_diagnostics` (syntax, lowering, name resolution)
/// plus this crate's type diagnostics. This is the gate emission checks
/// (`emit_js` refuses while it is non-empty).
#[salsa::tracked(returns(clone), no_eq)]
pub fn module_diagnostics(db: &dyn Db, package: Package, file: SourceFile) -> Vec<Diagnostic> {
  let mut diagnostics = togi_hir::module_diagnostics(db, package, file);
  diagnostics.extend(module_type_diagnostics(db, package, file));
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

/// A deterministic `--types` dump of a module: every function signature
/// (with inferred returns for private functions), every `let` binding
/// type, and the lowered `struct`/`enum`/`type` declarations.
#[must_use]
pub fn dump_types(db: &dyn Db, package: Package, file: SourceFile) -> String {
  let tree = togi_hir::module_item_tree(db, file);
  let mut out = String::new();
  for item in &tree.items {
    match item {
      Item::Function(fn_item) => dump_fn(&mut out, db, package, file, fn_item),
      Item::TopLevel(top) => {
        let inferred = infer_body(db, package, file, top.id);
        dump_bindings(&mut out, &inferred.bindings, "");
      },
      Item::ExportDefault(default_item) => {
        let inferred = infer_body(db, package, file, default_item.id);
        dump_bindings(&mut out, &inferred.bindings, "");
      },
      Item::Struct(struct_item) => dump_struct(&mut out, db, package, file, struct_item),
      Item::Enum(enum_item) => dump_enum(&mut out, db, package, file, enum_item),
      Item::TypeAlias(alias_item) => {
        let target = crate::signatures::type_alias_target(db, package, file, alias_item.id);
        let generics = dump_generics(&target.generic_params);
        let ty = target.ty.unwrap_or_else(Type::unknown);
        let _ = writeln!(out, "type {}{generics} = {ty}", alias_item.name);
      },
      _ => {},
    }
  }
  out
}

fn dump_generics(names: &[String]) -> String {
  if names.is_empty() {
    String::new()
  } else {
    format!("<{}>", names.join(", "))
  }
}

fn dump_bindings(out: &mut String, bindings: &[BindingType], indent: &str) {
  for binding in bindings {
    let _ = writeln!(out, "{indent}let {}: {}", binding.name, binding.ty);
  }
}

fn dump_fn(
  out: &mut String,
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  fn_item: &togi_hir::FnItem,
) {
  let sig = item_signature(db, package, file, fn_item.id);
  let inferred = infer_body(db, package, file, fn_item.id);
  let ret = sig
    .return_type
    .clone()
    .or_else(|| inferred.return_type.clone())
    .unwrap_or_else(Type::unknown);
  let generics = dump_generics(&sig.generic_params);
  let params: Vec<String> = sig
    .params
    .iter()
    .map(|param| {
      param
        .ty
        .as_ref()
        .map_or_else(|| param.name.clone(), |ty| format!("{}: {ty}", param.name))
    })
    .collect();
  let _ = writeln!(
    out,
    "fn {}{generics}({}) -> {ret}",
    fn_item.name,
    params.join(", ")
  );
  dump_bindings(out, &inferred.bindings, "  ");
}

fn dump_struct(
  out: &mut String,
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  struct_item: &togi_hir::StructItem,
) {
  let fields = struct_fields(db, package, file, struct_item.id);
  let generics = dump_generics(&fields.generic_params);
  let parts: Vec<String> = fields.fields.iter().map(dump_field).collect();
  let _ = writeln!(
    out,
    "struct {}{generics}({})",
    struct_item.name,
    parts.join(", ")
  );
}

fn dump_enum(
  out: &mut String,
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  enum_item: &togi_hir::EnumItem,
) {
  let enums = enum_variants(db, package, file, enum_item.id);
  let generics = dump_generics(&enums.generic_params);
  let _ = writeln!(out, "enum {}{generics} {{", enum_item.name);
  for variant in &enums.variants {
    if variant.fields.is_empty() {
      let _ = writeln!(out, "  {},", variant.name);
    } else {
      let parts: Vec<String> = variant.fields.iter().map(dump_field).collect();
      let _ = writeln!(out, "  {}({}),", variant.name, parts.join(", "));
    }
  }
  out.push_str("}\n");
}

fn dump_field(field: &crate::signatures::FieldSig) -> String {
  field.name.as_ref().map_or_else(
    || format!("{}", field.ty),
    |name| format!("{name}: {}", field.ty),
  )
}

/// Whether `ty` mentions `Unknown` anywhere (an inferred binding type
/// with an undetermined part is not reused across items: it would
/// freeze a variable that should unify at each use).
fn contains_unknown(ty: &Type) -> bool {
  match ty.data() {
    TypeData::Unknown => true,
    TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) => contains_unknown(elem),
    TypeData::Map(a, b) => contains_unknown(a) || contains_unknown(b),
    TypeData::Tuple(elems) => elems.iter().any(contains_unknown),
    TypeData::Function { params, ret, .. } =>
      params.iter().any(contains_unknown) || contains_unknown(ret),
    TypeData::Record { fields, .. } => fields.iter().any(|(_, ty)| contains_unknown(ty)),
    TypeData::Nominal { args, .. } => args.iter().any(contains_unknown),
    TypeData::Union(members) => members.iter().any(contains_unknown),
    _ => false,
  }
}

/// The type of a number literal as written: `…n` is `BigInt`, an integer
/// spelling is `Int`, anything with a fraction/exponent is `Number`.
fn number_literal_type(text: &str) -> Type {
  let trimmed = text.trim_end_matches('n');
  let clean: String = trimmed.chars().filter(|ch| *ch != '_').collect();
  if text.ends_with('n') {
    return Type::big_int();
  }
  let lower = clean.to_ascii_lowercase();
  if lower.starts_with("0x") || lower.starts_with("0b") || lower.starts_with("0o") {
    return Type::int();
  }
  if clean.contains('.') || clean.contains('e') {
    Type::number()
  } else {
    Type::int()
  }
}

/// One call argument, normalized for checking.
#[derive(Clone)]
struct ArgRef {
  expr: ExprId,
  named: Option<String>,
  spread: bool,
}

struct Checker<'a> {
  db: &'a dyn Db,
  package: Package,
  file: SourceFile,
  item_id: ItemId,
  body: Body,
  tree: ModuleItemTree,
  signature: crate::signatures::FnSignature,
  resolved_exprs: BTreeMap<ExprId, ResolvedExpr>,
  resolved_patterns: BTreeMap<PatternId, ResolvedPattern>,
  subs: BTreeMap<u32, Type>,
  next_var: u32,
  scopes: Vec<BTreeMap<String, Type>>,
  issues: Vec<TypeIssue>,
  expr_types: BTreeMap<ExprId, Type>,
  pattern_types: BTreeMap<PatternId, Type>,
  bindings: Vec<(String, Type, PatternId)>,
  /// Stack of enclosing-function return expectations (annotations or a
  /// fresh variable for an inferred return).
  return_stack: Vec<Type>,
  depth: usize,
  /// Types for top-level `let`s referenced from this body (annotation
  /// when written, else one cached variable per name).
  module_lets: BTreeMap<String, Type>,
}

impl<'a> Checker<'a> {
  fn new(db: &'a dyn Db, package: Package, file: SourceFile, item: ItemId, body: &Body) -> Self {
    let tree = togi_hir::module_item_tree(db, file);
    let signature = item_signature(db, package, file, item);
    let resolved = togi_hir::resolve_body(db, package, file, item);
    Self {
      db,
      package,
      file,
      item_id: item,
      body: body.clone(),
      tree,
      signature,
      resolved_exprs: resolved.exprs.into_iter().collect(),
      resolved_patterns: resolved.patterns.into_iter().collect(),
      subs: BTreeMap::new(),
      next_var: 0,
      scopes: vec![BTreeMap::new()],
      issues: Vec::new(),
      expr_types: BTreeMap::new(),
      pattern_types: BTreeMap::new(),
      bindings: Vec::new(),
      return_stack: Vec::new(),
      depth: 0,
      module_lets: BTreeMap::new(),
    }
  }

  fn run(&mut self) -> BodyTypes {
    let is_function = matches!(
      self.tree.items.get(self.item_id.index()),
      Some(Item::Function(_))
    );
    let expected_ret: Option<Type> = if is_function {
      Some(
        self
          .signature
          .return_type
          .clone()
          .unwrap_or_else(|| self.fresh()),
      )
    } else {
      None
    };
    if let Some(ret) = &expected_ret {
      self.return_stack.push(ret.clone());
    }
    // Parameters (their signature types; a missing annotation is a
    // fresh variable so the body can still be checked).
    let mut param_scope: BTreeMap<String, Type> = BTreeMap::new();
    if is_function {
      for param in self.signature.params.clone() {
        let ty = param.ty.unwrap_or_else(|| self.fresh());
        param_scope.insert(param.name, ty);
      }
    }
    self.scopes[0].clone_from(&param_scope);
    for statement in self.body.statements.clone() {
      self.process_statement(&statement);
    }
    let mut return_type = expected_ret.clone();
    if let Some(tail) = self.body.tail {
      if is_function && self.signature.return_type.is_some() {
        self.infer(tail, expected_ret.as_ref());
      } else {
        let tail_ty = self.infer(tail, None);
        if is_function {
          let ret = expected_ret.unwrap_or_else(Type::unknown);
          let _ = self.assignable(&ret, &tail_ty);
        }
      }
    }
    if is_function {
      if let Some(ret) = &return_type {
        let pruned = self.prune(ret);
        return_type = Some(pruned);
      }
    } else {
      return_type = None;
    }
    let expr_types = self
      .body
      .exprs
      .iter()
      .enumerate()
      .map(|(index, _)| {
        let id = ExprId(u32::try_from(index).unwrap_or(u32::MAX));
        (
          id,
          self
            .expr_types
            .get(&id)
            .map_or_else(Type::unknown, |ty| self.prune(ty)),
        )
      })
      .collect();
    let pattern_types = self
      .body
      .patterns
      .iter()
      .enumerate()
      .map(|(index, _)| {
        let id = PatternId(u32::try_from(index).unwrap_or(u32::MAX));
        (
          id,
          self
            .pattern_types
            .get(&id)
            .map_or_else(Type::unknown, |ty| self.prune(ty)),
        )
      })
      .collect();
    let bindings = self
      .bindings
      .iter()
      .map(|(name, ty, pattern)| BindingType {
        name: name.clone(),
        ty: self.prune(ty),
        pattern: *pattern,
      })
      .collect();
    BodyTypes {
      expr_types,
      pattern_types,
      bindings,
      return_type,
      issues: std::mem::take(&mut self.issues),
    }
  }

  fn fresh(&mut self) -> Type {
    let id = self.next_var;
    self.next_var += 1;
    Type::var(id)
  }

  /// Resolves inference variables (and merged row variables) in `ty`
  /// for a finished result: an unbound variable becomes `Unknown`, an
  /// unbound row variable an open tail.
  fn prune(&self, ty: &Type) -> Type {
    self.prune_seen(ty, &mut BTreeSet::new(), true)
  }

  /// Like [`Self::prune`] but keeps unbound variables: the working
  /// resolution comparisons bind through.
  fn resolve(&self, ty: &Type) -> Type {
    self.prune_seen(ty, &mut BTreeSet::new(), false)
  }

  fn prune_seen(&self, ty: &Type, seen: &mut BTreeSet<u32>, finished: bool) -> Type {
    match ty.data() {
      TypeData::Var(id) => {
        if !seen.insert(*id) {
          return Type::unknown();
        }
        if let Some(bound) = self.subs.get(id) {
          let bound = self.prune_seen(bound, seen, finished);
          seen.remove(id);
          bound
        } else {
          seen.remove(id);
          if finished {
            Type::unknown()
          } else {
            ty.clone()
          }
        }
      },
      TypeData::Array(elem) => Type::array(self.prune_seen(elem, seen, finished)),
      TypeData::Map(key, value) => Type::map(
        self.prune_seen(key, seen, finished),
        self.prune_seen(value, seen, finished),
      ),
      TypeData::Set(elem) => Type::set(self.prune_seen(elem, seen, finished)),
      TypeData::Promise(inner) => Type::promise(self.prune_seen(inner, seen, finished)),
      TypeData::Tuple(elems) => Type::tuple(
        elems
          .iter()
          .map(|elem| self.prune_seen(elem, seen, finished))
          .collect(),
      ),
      TypeData::Function {
        params,
        ret,
        effects,
      } => Type::new(TypeData::Function {
        params: params
          .iter()
          .map(|param| self.prune_seen(param, seen, finished))
          .collect(),
        ret: Box::new(self.prune_seen(ret, seen, finished)),
        effects: effects.clone(),
      }),
      TypeData::Record { fields, tail } => {
        let mut merged: Vec<(String, Type)> = fields
          .iter()
          .map(|(name, field_ty)| (name.clone(), self.prune_seen(field_ty, seen, finished)))
          .collect();
        let pruned_tail = match tail {
          RowTail::Closed | RowTail::Open => *tail,
          RowTail::Var(id) => self.subs.get(id).map_or(
            if finished {
              RowTail::Open
            } else {
              RowTail::Var(*id)
            },
            |bound| {
              if let TypeData::Record {
                fields: bound_fields,
                tail: bound_tail,
              } = bound.data()
              {
                for (name, field_ty) in bound_fields {
                  if !merged.iter().any(|(existing, _)| existing == name) {
                    merged.push((name.clone(), self.prune_seen(field_ty, seen, finished)));
                  }
                }
                match bound_tail {
                  RowTail::Var(inner) => RowTail::Var(*inner),
                  other => *other,
                }
              } else {
                RowTail::Open
              }
            },
          ),
        };
        Type::new(TypeData::Record {
          fields: merged,
          tail: pruned_tail,
        })
      },
      TypeData::Nominal { decl, name, args } => Type::new(TypeData::Nominal {
        decl: decl.clone(),
        name: name.clone(),
        args: args
          .iter()
          .map(|arg| self.prune_seen(arg, seen, finished))
          .collect(),
      }),
      TypeData::Union(members) => Type::new(TypeData::Union(
        members
          .iter()
          .map(|member| self.prune_seen(member, seen, finished))
          .collect(),
      )),
      _ => ty.clone(),
    }
  }

  fn occurs(&self, id: u32, ty: &Type, depth: usize) -> bool {
    if depth > 64 {
      return true;
    }
    let pruned_ref = ty.clone();
    match pruned_ref.data() {
      TypeData::Var(other) =>
        *other == id
          || self
            .subs
            .get(other)
            .is_some_and(|bound| self.occurs(id, bound, depth + 1)),
      TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) =>
        self.occurs(id, elem, depth + 1),
      TypeData::Map(a, b) => self.occurs(id, a, depth + 1) || self.occurs(id, b, depth + 1),
      TypeData::Tuple(elems) => elems.iter().any(|elem| self.occurs(id, elem, depth + 1)),
      TypeData::Function { params, ret, .. } =>
        params.iter().any(|param| self.occurs(id, param, depth + 1))
          || self.occurs(id, ret, depth + 1),
      TypeData::Record { fields, .. } => fields
        .iter()
        .any(|(_, field_ty)| self.occurs(id, field_ty, depth + 1)),
      TypeData::Nominal { args, .. } => args.iter().any(|arg| self.occurs(id, arg, depth + 1)),
      TypeData::Union(members) => members
        .iter()
        .any(|member| self.occurs(id, member, depth + 1)),
      _ => false,
    }
  }

  fn bind_var(&mut self, id: u32, ty: &Type) -> bool {
    if self.occurs(id, ty, 0) {
      return false;
    }
    self.subs.insert(id, ty.clone());
    true
  }

  /// Whether `found` fits `expected`, binding inference variables as
  /// needed. The rules: `Extern` fits and is fit by everything;
  /// `Unknown` accepts any argument but fits nothing else; `Int` fits
  /// `Number` but not vice versa; `Never` fits everything; records are
  /// width-subtyped (a fresh literal's excess fields are reported by
  /// the literal checker, not here).
  fn assignable(&mut self, expected: &Type, found: &Type) -> bool {
    let expected = self.resolve(expected);
    let found = self.resolve(found);
    if expected.is_extern() || found.is_extern() {
      return true;
    }
    if found.is_never() {
      return true;
    }
    if expected.is_unknown() {
      return true;
    }
    if found.is_unknown() {
      return false;
    }
    match (expected.data(), found.data()) {
      (TypeData::Var(id), _) => {
        let id = *id;
        self.bind_var(id, &found)
      },
      (_, TypeData::Var(id)) => {
        let id = *id;
        self.bind_var(id, &expected)
      },
      (TypeData::Number, TypeData::Int) => true,
      (TypeData::Int, TypeData::Number) => false,
      (TypeData::Union(members), _) => {
        let members = members.clone();
        members
          .iter()
          .any(|member| self.assignable_snapshot(member, &found))
      },
      (_, TypeData::Union(members)) => {
        let members = members.clone();
        members.iter().all(|member| {
          let member = member.clone();
          self.assignable(&expected, &member)
        })
      },
      (TypeData::Array(e), TypeData::Array(f))
      | (TypeData::Set(e), TypeData::Set(f))
      | (TypeData::Promise(e), TypeData::Promise(f)) => {
        let (e, f) = (e.clone(), f.clone());
        self.assignable(&e, &f)
      },
      (TypeData::Map(ek, ev), TypeData::Map(fk, fv)) => {
        let (ek, ev, fk, fv) = (ek.clone(), ev.clone(), fk.clone(), fv.clone());
        self.assignable(&ek, &fk) && self.assignable(&ev, &fv)
      },
      (TypeData::Tuple(es), TypeData::Tuple(fs)) =>
        es.len() == fs.len()
          && es
            .iter()
            .zip(fs.iter())
            .all(|(e, f)| self.assignable(&e.clone(), &f.clone())),
      (
        TypeData::Function {
          params: ep,
          ret: er,
          ..
        },
        TypeData::Function {
          params: fp,
          ret: fr,
          ..
        },
      ) => {
        let (ep, er, fp, fr) = (ep.clone(), er.clone(), fp.clone(), fr.clone());
        ep.len() == fp.len()
          && ep
            .iter()
            .zip(fp.iter())
            .all(|(e, f)| self.assignable(&e.clone(), &f.clone()))
          && self.assignable(&er, &fr)
      },
      (TypeData::Record { .. }, TypeData::Record { .. }) =>
        self.record_assignable(&expected, &found),
      (TypeData::Nominal { .. }, TypeData::Nominal { .. }) =>
        self.nominal_assignable(&expected, &found),
      _ => {
        // A record literal may stand where a struct is expected and a
        // struct where a record is expected (structs are plain object
        // types at runtime, ADR-0021).
        if let Some(expected_record) = self.nominal_as_record(&expected) {
          return self.record_assignable(&expected_record, &found);
        }
        if let Some(found_record) = self.nominal_as_record(&found) {
          return self.record_assignable(&expected, &found_record);
        }
        expected == found
      },
    }
  }

  fn nominal_assignable(&mut self, expected: &Type, found: &Type) -> bool {
    let (
      TypeData::Nominal {
        decl: ed, args: ea, ..
      },
      TypeData::Nominal {
        decl: fd, args: fa, ..
      },
    ) = (expected.data(), found.data())
    else {
      return false;
    };
    if ed != fd {
      return false;
    }
    let (ea, fa) = (ea.clone(), fa.clone());
    ea.len() == fa.len()
      && ea
        .iter()
        .zip(fa.iter())
        .all(|(e, f)| self.assignable(&e.clone(), &f.clone()))
  }

  fn assignable_snapshot(&mut self, expected: &Type, found: &Type) -> bool {
    let saved = self.subs.clone();
    let saved_next = self.next_var;
    let ok = self.assignable(expected, found);
    if !ok {
      self.subs = saved;
      self.next_var = saved_next;
    }
    ok
  }

  fn record_assignable(&mut self, expected: &Type, found: &Type) -> bool {
    let (
      TypeData::Record {
        fields: expected_fields,
        ..
      },
      TypeData::Record {
        fields: found_fields,
        tail: found_tail,
      },
    ) = (expected.data(), found.data())
    else {
      return false;
    };
    let (expected_fields, found_fields, found_tail) =
      (expected_fields.clone(), found_fields.clone(), *found_tail);
    let mut missing: Vec<(String, Type)> = Vec::new();
    for (name, expected_ty) in &expected_fields {
      match found_fields
        .iter()
        .find(|(found_name, _)| found_name == name)
      {
        Some((_, found_ty)) => {
          let (expected_ty, found_ty) = (expected_ty.clone(), found_ty.clone());
          if !self.assignable(&expected_ty, &found_ty) {
            return false;
          }
        },
        None => match found_tail {
          RowTail::Var(_) => missing.push((name.clone(), expected_ty.clone())),
          RowTail::Open => {},
          RowTail::Closed => return false,
        },
      }
    }
    if let RowTail::Var(id) = found_tail
      && !missing.is_empty()
    {
      self.subs.insert(
        id,
        Type::new(TypeData::Record {
          fields: missing,
          tail: RowTail::Closed,
        }),
      );
    }
    true
  }

  /// The fields of a nominal struct type, instantiated with its
  /// arguments; `None` for enums and non-nominals.
  fn nominal_as_record(&mut self, ty: &Type) -> Option<Type> {
    let (decl, args) = match ty.data() {
      TypeData::Nominal { decl, args, .. } => (decl.clone(), args.clone()),
      _ => return None,
    };
    if decl.module == "core" {
      return None;
    }
    let file = togi_db::package_file(self.db, self.package, decl.module.clone())?;
    let tree = togi_hir::module_item_tree(self.db, file);
    let origin = local_decl(&tree, file, &decl.name)?;
    if origin.kind != crate::signatures::DeclKind::Struct {
      return None;
    }
    let fields = struct_fields(self.db, self.package, file, origin.item);
    let inst = self.instantiate_fields(&fields.owner, &fields.generic_params, &args);
    let lowered: Vec<(String, Type)> = fields
      .fields
      .iter()
      .filter_map(|field| {
        field
          .name
          .clone()
          .map(|name| (name, Self::subst_params(&inst, &field.ty)))
      })
      .collect();
    Some(Type::record(lowered))
  }

  /// Maps a declaration's generic parameters to fresh variables (or to
  /// `given` arguments when supplied).
  fn instantiate_params(
    &mut self,
    owner: &str,
    names: &[String],
    given: &[Type],
  ) -> BTreeMap<(String, u32), Type> {
    let mut map = BTreeMap::new();
    for (index, _name) in names.iter().enumerate() {
      let key = (owner.to_owned(), u32::try_from(index).unwrap_or(u32::MAX));
      let ty = given.get(index).cloned().unwrap_or_else(|| self.fresh());
      map.insert(key, ty);
    }
    map
  }

  fn instantiate_fields(
    &mut self,
    owner: &str,
    names: &[String],
    given: &[Type],
  ) -> BTreeMap<(String, u32), Type> {
    self.instantiate_params(owner, names, given)
  }

  /// Substitutes generic parameters in `ty` by `map`.
  fn subst_params(map: &BTreeMap<(String, u32), Type>, ty: &Type) -> Type {
    match ty.data() {
      TypeData::Param { owner, index, .. } => map
        .get(&(owner.clone(), *index))
        .cloned()
        .unwrap_or_else(|| ty.clone()),
      TypeData::Array(elem) => Type::array(Self::subst_params(map, elem)),
      TypeData::Set(elem) => Type::set(Self::subst_params(map, elem)),
      TypeData::Promise(inner) => Type::promise(Self::subst_params(map, inner)),
      TypeData::Map(key, value) =>
        Type::map(Self::subst_params(map, key), Self::subst_params(map, value)),
      TypeData::Tuple(elems) => Type::tuple(
        elems
          .iter()
          .map(|elem| Self::subst_params(map, elem))
          .collect(),
      ),
      TypeData::Function {
        params,
        ret,
        effects,
      } => Type::new(TypeData::Function {
        params: params
          .iter()
          .map(|param| Self::subst_params(map, param))
          .collect(),
        ret: Box::new(Self::subst_params(map, ret)),
        effects: effects.clone(),
      }),
      TypeData::Record { fields, tail } => Type::new(TypeData::Record {
        fields: fields
          .iter()
          .map(|(name, field_ty)| (name.clone(), Self::subst_params(map, field_ty)))
          .collect(),
        tail: *tail,
      }),
      TypeData::Nominal { decl, name, args } => Type::new(TypeData::Nominal {
        decl: decl.clone(),
        name: name.clone(),
        args: args
          .iter()
          .map(|arg| Self::subst_params(map, arg))
          .collect(),
      }),
      TypeData::Union(members) => Type::new(TypeData::Union(
        members
          .iter()
          .map(|member| Self::subst_params(map, member))
          .collect(),
      )),
      _ => ty.clone(),
    }
  }

  fn instantiate_with(
    &mut self,
    map: &mut BTreeMap<(String, u32), Type>,
    only_owner: &str,
    ty: &Type,
  ) -> Type {
    match ty.data() {
      TypeData::Param { owner, index, .. } if owner == only_owner => map
        .entry((owner.clone(), *index))
        .or_insert_with(|| self.fresh())
        .clone(),
      TypeData::Array(elem) => {
        let elem = self.instantiate_with(map, only_owner, elem);
        Type::array(elem)
      },
      TypeData::Set(elem) => {
        let elem = self.instantiate_with(map, only_owner, elem);
        Type::set(elem)
      },
      TypeData::Promise(inner) => {
        let inner = self.instantiate_with(map, only_owner, inner);
        Type::promise(inner)
      },
      TypeData::Map(key, value) => {
        let key = self.instantiate_with(map, only_owner, key);
        let value = self.instantiate_with(map, only_owner, value);
        Type::map(key, value)
      },
      TypeData::Tuple(elems) => {
        let lowered: Vec<Type> = elems
          .iter()
          .map(|elem| self.instantiate_with(map, only_owner, elem))
          .collect();
        Type::tuple(lowered)
      },
      TypeData::Function {
        params,
        ret,
        effects,
      } => {
        let lowered_params: Vec<Type> = params
          .iter()
          .map(|param| self.instantiate_with(map, only_owner, param))
          .collect();
        let lowered_ret = self.instantiate_with(map, only_owner, ret);
        Type::new(TypeData::Function {
          params: lowered_params,
          ret: Box::new(lowered_ret),
          effects: effects.clone(),
        })
      },
      TypeData::Record { fields, tail } => {
        let lowered: Vec<(String, Type)> = fields
          .iter()
          .map(|(name, field_ty)| {
            (
              name.clone(),
              self.instantiate_with(map, only_owner, field_ty),
            )
          })
          .collect();
        Type::new(TypeData::Record {
          fields: lowered,
          tail: *tail,
        })
      },
      TypeData::Nominal { decl, name, args } => {
        let lowered: Vec<Type> = args
          .iter()
          .map(|arg| self.instantiate_with(map, only_owner, arg))
          .collect();
        Type::new(TypeData::Nominal {
          decl: decl.clone(),
          name: name.clone(),
          args: lowered,
        })
      },
      TypeData::Union(members) => {
        let lowered: Vec<Type> = members
          .iter()
          .map(|member| self.instantiate_with(map, only_owner, member))
          .collect();
        Type::new(TypeData::Union(lowered))
      },
      _ => ty.clone(),
    }
  }

  fn mismatch(&mut self, at: IssueAt, expected: &Type, found: &Type) {
    let expected = self.prune(expected);
    let found = self.prune(found);
    self.issues.push(TypeIssue::new(
      TYPE_MISMATCH_CODE,
      format!(
        "expected {}, found {}",
        expected.print_abbreviated(),
        found.print_abbreviated()
      ),
      at,
    ));
  }

  fn lookup(&mut self, name: &str) -> Option<Type> {
    for scope in self.scopes.iter().rev() {
      if let Some(ty) = scope.get(name) {
        return Some(ty.clone());
      }
    }
    if let Some(ty) = self.module_lets.get(name) {
      return Some(ty.clone());
    }
    // A top-level `let` (annotation cached) or function of this module.
    if let Some(ty) = self.module_binding(name) {
      self.module_lets.insert(name.to_owned(), ty.clone());
      return Some(ty);
    }
    // An import.
    if let Some(ty) = self.import_binding_type(name) {
      self.module_lets.insert(name.to_owned(), ty.clone());
      return Some(ty);
    }
    if togi_hir::JS_GLOBALS.contains(&name) {
      return Some(Type::extern_());
    }
    None
  }

  fn module_binding(&mut self, name: &str) -> Option<Type> {
    for item in self.tree.items.clone() {
      match &item {
        Item::Function(fn_item) if fn_item.name == name => {
          let sig = item_signature(self.db, self.package, self.file, fn_item.id);
          return Some(self.signature_function_type(&sig));
        },
        Item::TopLevel(top) => {
          if let Some(ty) = self.top_level_let_annotation(top.id, name) {
            return Some(ty);
          }
          // An unannotated top-level `let` from an earlier item (or any
          // top-level `let` seen from a function body): reuse that
          // item's inferred binding type when it is fully determined.
          // Top-level-to-top-level lookups only go backwards in source
          // order, so this chain cannot cycle.
          if self.allows_top_infer(top.id)
            && let Some(bound) = infer_body(self.db, self.package, self.file, top.id)
              .bindings
              .iter()
              .find(|binding| binding.name == name)
              .map(|binding| binding.ty.clone())
            && !contains_unknown(&bound)
            && !bound.is_extern()
          {
            return Some(bound);
          }
        },
        _ => {},
      }
    }
    None
  }

  /// Whether inferring the top-level item `target` from this body is
  /// acyclic: function/export-default bodies may read any top-level
  /// `let`; a top-level body may read only earlier ones (sequential
  /// top-level scope).
  fn allows_top_infer(&self, target: ItemId) -> bool {
    match self.tree.items.get(self.item_id.index()) {
      Some(Item::Function(_) | Item::ExportDefault(_)) => true,
      Some(Item::TopLevel(_)) => target.index() < self.item_id.index(),
      _ => false,
    }
  }

  /// The annotation of a top-level `let name: T = …` item, if written.
  fn top_level_let_annotation(&self, item: ItemId, name: &str) -> Option<Type> {
    let body = togi_hir::function_body(self.db, self.file, item);
    for statement in &body.statements {
      if let Statement::Let {
        pattern,
        ty: Some(ty),
        ..
      } = statement
        && let Some(Pattern::Identifier { name: bound, .. } | Pattern::Bind { name: bound, .. }) =
          body.patterns.get(pattern.index())
        && bound == name
      {
        let shim = ModuleItemTree {
          items: self.tree.items.clone(),
          types: body.types.clone(),
        };
        let mut ctx2 = LowerCtx::for_body(
          self.db,
          self.package,
          self.file,
          BTreeMap::new(),
          IssueAt::Item,
        );
        return Some(ctx2.lower(&shim, self.file, *ty, false));
      }
    }
    None
  }

  fn signature_function_type(&mut self, sig: &crate::signatures::FnSignature) -> Type {
    let sig = sig.clone();
    let mut map: BTreeMap<(String, u32), Type> = BTreeMap::new();
    let owner = sig.owner.clone();
    let mut params: Vec<Type> = Vec::new();
    for param in &sig.params {
      let ty = match &param.ty {
        Some(ty) => self.instantiate_with(&mut map, &owner, ty),
        None => self.fresh(),
      };
      params.push(ty);
    }
    let ret = match &sig.return_type {
      Some(ty) => self.instantiate_with(&mut map, &owner, ty),
      None => self.fresh(),
    };
    Type::function(params, ret)
  }

  fn import_binding_type(&mut self, name: &str) -> Option<Type> {
    for item in &self.tree.items {
      if let Item::Import(import) = item
        && let Some(binding) = import.bindings.iter().find(|binding| binding.local == name)
      {
        let source = import.source.as_deref()?;
        let Some(target) =
          crate::signatures::target_module(self.db, self.package, self.file.path(self.db), source)
        else {
          return Some(Type::extern_());
        };
        if binding.kind == togi_hir::ImportBindingKind::Namespace {
          return Some(Type::extern_());
        }
        let Some((origin_file, origin_name)) = crate::signatures::export_origin(
          self.db,
          self.package,
          target,
          &binding.imported,
          &mut BTreeSet::new(),
        ) else {
          return Some(Type::extern_());
        };
        let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
        for origin_item in &origin_tree.items {
          if let Item::Function(fn_item) = origin_item
            && fn_item.name == origin_name
          {
            let sig = item_signature(self.db, self.package, origin_file, fn_item.id);
            return Some(self.signature_function_type(&sig));
          }
        }
        return Some(Type::extern_());
      }
    }
    None
  }

  fn body_type(&mut self, id: HirTypeId, top_param: bool, at: IssueAt) -> Type {
    let shim = ModuleItemTree {
      items: self.tree.items.clone(),
      types: self.body.types.clone(),
    };
    let generics = body_generics(&self.signature);
    let mut ctx = LowerCtx::for_body(self.db, self.package, self.file, generics, at);
    let lowered = ctx.lower(&shim, self.file, id, top_param);
    ctx.issues.iter().for_each(|issue| {
      if !self.issues.contains(issue) {
        self.issues.push(issue.clone());
      }
    });
    lowered
  }

  /// The path segments of a name/path/member expression (`a.b.c`,
  /// `a::B::C` — both flatten the same way here).
  fn path_segments(&mut self, id: ExprId) -> Vec<String> {
    let mut depth = 0;
    self.path_segments_inner(id, &mut depth)
  }

  fn path_segments_inner(&mut self, id: ExprId, depth: &mut usize) -> Vec<String> {
    if *depth > 64 {
      return Vec::new();
    }
    *depth += 1;
    let Some(expr) = self.body.exprs.get(id.index()).cloned() else {
      return Vec::new();
    };
    match &expr {
      Expr::Name(name) => vec![name.clone()],
      Expr::Path(segments) => segments.clone(),
      Expr::Member { object, name } => {
        let mut segments = self.path_segments_inner(*object, depth);
        segments.push(name.clone());
        segments
      },
      _ => Vec::new(),
    }
  }

  /// Resolves a constructor target to its declaration origin, using the
  /// written path when the callee/pattern carries one.
  fn constructor_origin(
    &self,
    target: &ConstructorTarget,
    written: &[String],
  ) -> Option<DeclOrigin> {
    let type_segments: &[String] = if target.kind == ConstructorKind::Variant && written.len() > 1 {
      &written[.. written.len() - 1]
    } else {
      written
    };
    if !type_segments.is_empty()
      && let Some(origin) = resolve_decl_for_path(self.db, self.package, self.file, type_segments)
    {
      return Some(origin);
    }
    let fallback: Vec<String> = if target.kind == ConstructorKind::Struct {
      vec![target.name.clone()]
    } else {
      vec![target.enum_name.clone()]
    };
    if fallback[0].is_empty() {
      return None;
    }
    resolve_decl_for_path(self.db, self.package, self.file, &fallback)
  }

  /// Field types of a constructor (instantiated), plus its nominal type
  /// factory: `(fields, decl key)`.
  fn constructor_fields(
    &mut self,
    origin: DeclOrigin,
    variant: Option<&str>,
    given_args: &[Type],
  ) -> (Vec<FieldSig>, BTreeMap<(String, u32), Type>) {
    let (owner, generic_names, variant_fields) = match origin.kind {
      crate::signatures::DeclKind::Struct => {
        let fields = struct_fields(self.db, self.package, origin.file, origin.item);
        (
          fields.owner.clone(),
          fields.generic_params.clone(),
          fields.fields,
        )
      },
      crate::signatures::DeclKind::Enum => {
        let enums = enum_variants(self.db, self.package, origin.file, origin.item);
        let found = variant
          .and_then(|name| {
            enums
              .variants
              .iter()
              .find(|candidate| candidate.name == name)
          })
          .map_or_else(Vec::new, |found| found.fields.clone());
        (enums.owner.clone(), enums.generic_params, found)
      },
      crate::signatures::DeclKind::Alias => (String::new(), Vec::new(), Vec::new()),
    };
    let map = self.instantiate_fields(&owner, &generic_names, given_args);
    let instantiated = variant_fields
      .iter()
      .map(|field| FieldSig {
        name: field.name.clone(),
        ty: Self::subst_params(&map, &field.ty),
      })
      .collect();
    (instantiated, map)
  }

  fn process_statement(&mut self, statement: &Statement) {
    match statement {
      Statement::Let {
        pattern,
        init,
        ty,
        else_block,
      } => {
        let annotation = ty.map(|ty_id| self.body_type(ty_id, false, IssueAt::BodyType(ty_id)));
        if let Some(else_id) = else_block {
          let _ = self.infer(*else_id, Some(&Type::never()));
        }
        let subject = match &annotation {
          Some(ann) => {
            self.infer(*init, Some(ann));
            ann.clone()
          },
          None => self.infer(*init, None),
        };
        self.bind_pattern(*pattern, subject);
      },
      Statement::Assign {
        target,
        operator,
        value,
      } => {
        let target_ty = self.infer(*target, None);
        match operator {
          Some(op) => {
            let value_ty = self.infer(*value, None);
            let _ = self.binary_result(*op, &target_ty, &value_ty, *value, *target, false);
          },
          None => {
            if !self.resolve(&target_ty).is_extern()
              && !matches!(self.resolve(&target_ty).data(), TypeData::Var(_))
            {
              let expected = target_ty.clone();
              let found = self.infer(*value, None);
              if !self.assignable_snapshot(&expected, &found) {
                // Re-run for real to bind/record precisely once.
                self.mismatch(IssueAt::Expr(*value), &expected, &found);
              }
            } else {
              let _ = self.infer(*value, None);
            }
          },
        }
      },
      Statement::Expr(id) => {
        let _ = self.infer(*id, None);
      },
      Statement::Return(value) => {
        self.infer_return(*value);
      },
      Statement::Break | Statement::Continue | Statement::Unsupported { .. } => {},
      Statement::For {
        pattern,
        iterable,
        body,
      } => {
        let elem = match iterable {
          ForIterable::Range { start, end, .. } => {
            let start_ty = self.infer(*start, None);
            let end_ty = self.infer(*end, None);
            self.check_int(*start, &start_ty);
            self.check_int(*end, &end_ty);
            Type::int()
          },
          ForIterable::Expr(id) => {
            let iterated = self.infer(*id, None);
            self.iter_elem_type(&iterated)
          },
        };
        self.scopes.push(BTreeMap::new());
        self.bind_pattern(*pattern, elem);
        let _ = self.infer(*body, None);
        self.scopes.pop();
      },
      Statement::While { condition, body } => {
        self.scopes.push(BTreeMap::new());
        match condition {
          IfCondition::Expr(id) => {
            let _ = self.infer(*id, None);
          },
          IfCondition::Let { pattern, value } => {
            let subject = self.infer(*value, None);
            self.bind_pattern(*pattern, subject);
          },
        }
        let _ = self.infer(*body, None);
        self.scopes.pop();
      },
    }
  }

  fn check_int(&mut self, at_id: ExprId, ty: &Type) {
    let pruned = self.resolve(ty);
    if pruned.is_int() || pruned.is_extern() {
      return;
    }
    if matches!(pruned.data(), TypeData::Var(_)) {
      // Prune turns free vars into Unknown; a still-variable type is an
      // unbound inference variable, which an Int fits.
      return;
    }
    if pruned.is_unknown() {
      return;
    }
    self.issues.push(TypeIssue::new(
      INT_EXPECTED_CODE,
      format!("expected Int, found {pruned}"),
      IssueAt::Expr(at_id),
    ));
  }

  fn iter_elem_type(&mut self, iterated: &Type) -> Type {
    let pruned = self.resolve(iterated);
    match pruned.data() {
      TypeData::Array(elem) => (**elem).clone(),
      TypeData::Str => Type::string(),
      TypeData::Tuple(elems) => {
        let mut joined: Option<Type> = None;
        for elem in elems {
          joined =
            Some(joined.map_or_else(|| elem.clone(), |current| self.join_types(&current, elem)));
        }
        joined.unwrap_or_else(Type::unknown)
      },
      TypeData::Nominal { .. } =>
        if let Some((ok, _)) = pruned.result_args() {
          ok
        } else {
          Type::extern_()
        },
      _ => Type::extern_(),
    }
  }

  fn join_types(&mut self, a: &Type, b: &Type) -> Type {
    let a_pruned = self.resolve(a);
    let b_pruned = self.resolve(b);
    if a_pruned == b_pruned {
      return a_pruned;
    }
    if a_pruned.is_never() {
      return b_pruned;
    }
    if b_pruned.is_never() {
      return a_pruned;
    }
    if a_pruned.is_extern() {
      return b_pruned;
    }
    if b_pruned.is_extern() {
      return a_pruned;
    }
    match (a_pruned.data(), b_pruned.data()) {
      (TypeData::Int, TypeData::Number) | (TypeData::Number, TypeData::Int) => Type::number(),
      _ =>
        if self.assignable_snapshot(&a_pruned, &b_pruned) {
          a_pruned
        } else if self.assignable_snapshot(&b_pruned, &a_pruned) {
          b_pruned
        } else {
          Type::unknown()
        },
    }
  }

  fn infer_return(&mut self, value: Option<ExprId>) {
    let expected = self.return_stack.last().cloned();
    match value {
      Some(id) => match &expected {
        Some(expected) => {
          self.infer(id, Some(expected));
        },
        None => {
          let _ = self.infer(id, None);
        },
      },
      None => {
        if let Some(expected) = &expected
          && !self.assignable_snapshot(expected, &Type::unit())
        {
          let unit = Type::unit();
          self.mismatch(IssueAt::Item, expected, &unit);
        }
      },
    }
  }

  fn literal_check(&mut self, id: ExprId, candidate: &str, base: &Type, expected: &Type) {
    let expected_pruned = self.resolve(expected);
    match expected_pruned.data() {
      TypeData::Union(members) => {
        let members = members.clone();
        let ok = members.iter().any(|member| {
          matches!(member.data(), TypeData::Literal(text) if text.as_str() == candidate)
            || self.assignable_snapshot(member, base)
        });
        if !ok {
          self.issues.push(TypeIssue::new(
            TYPE_MISMATCH_CODE,
            format!(
              "expected {}, found {}",
              expected_pruned.print_abbreviated(),
              candidate
            ),
            IssueAt::Expr(id),
          ));
        }
      },
      TypeData::Literal(text) =>
        if text.as_str() != candidate {
          self.issues.push(TypeIssue::new(
            TYPE_MISMATCH_CODE,
            format!(
              "expected {}, found {}",
              expected_pruned.print_abbreviated(),
              candidate
            ),
            IssueAt::Expr(id),
          ));
        },
      _ =>
        if !self.assignable(expected, base) {
          self.mismatch(IssueAt::Expr(id), expected, base);
        },
    }
  }

  fn infer(&mut self, id: ExprId, expected: Option<&Type>) -> Type {
    if self.depth > MAX_DEPTH {
      return Type::extern_();
    }
    let Some(expr) = self.body.exprs.get(id.index()).cloned() else {
      return Type::unknown();
    };
    self.depth += 1;
    let (result, handled) = self.infer_inner(id, &expr, expected);
    self.depth -= 1;
    self.expr_types.insert(id, result.clone());
    if !handled
      && let Some(expected_ty) = expected
      && !self.assignable(expected_ty, &result)
    {
      self.mismatch(IssueAt::Expr(id), expected_ty, &result);
    }
    result
  }

  fn infer_inner(&mut self, id: ExprId, expr: &Expr, expected: Option<&Type>) -> (Type, bool) {
    // A classified constructor used as a value.
    if let Some(ResolvedExpr::Constructor(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let segments = self.path_segments(id);
      let ty = self.constructor_value_type(&target, &segments, expected);
      return (ty, false);
    }
    if let Some(ResolvedExpr::Number(_)) = self.resolved_exprs.get(&id) {
      return (Type::number(), false);
    }
    if let Some(result) = self.infer_simple(expr, expected) {
      return result;
    }
    if let Some(result) = self.infer_simple(expr, expected) {
      return result;
    }
    match expr {
      Expr::Name(name) => {
        let ty = self.lookup(name).unwrap_or_else(|| self.fresh());
        (ty, false)
      },
      Expr::Path(_) => (Type::extern_(), false),
      Expr::StringLiteral(value) => expected.map_or_else(
        || (Type::string(), false),
        |expected_ty| {
          let candidate = format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"));
          self.literal_check(id, &candidate, &Type::string(), expected_ty);
          (Type::string(), true)
        },
      ),
      Expr::NumberLiteral(text) => {
        let base = number_literal_type(text);
        expected.map_or_else(
          || (number_literal_type(text), false),
          |expected_ty| {
            self.literal_check(id, text, &base, expected_ty);
            (base, true)
          },
        )
      },
      Expr::BooleanLiteral(value) => expected.map_or_else(
        || (Type::bool_(), false),
        |expected_ty| {
          self.literal_check(id, &value.to_string(), &Type::bool_(), expected_ty);
          (Type::bool_(), true)
        },
      ),
      Expr::Array(elems) => self.infer_array(elems, expected),
      Expr::Tuple(elems) => self.infer_tuple(elems, expected),
      Expr::Record { fields } => self.infer_record(id, fields, expected),
      Expr::Template { exprs, .. } => (self.infer_template(exprs), false),
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => self.infer_if(condition, *then_branch, *else_branch, expected),
      Expr::Pipe { left, right } => {
        let result = self.infer_pipe(*left, *right);
        (result, false)
      },
      Expr::New { callee, args } => (self.infer_new(*callee, args), true),
      Expr::Match { subject, arms } => self.infer_match(*subject, arms, expected),
      Expr::Propagate(inner) => {
        let operand = self.infer(*inner, None);
        (self.propagate_result(&operand), false)
      },
      // The error slot is `Extern` this round (the JavaScript hole);
      // ADR-0013's `Result<T, Unknown>` typing lands with `?`.
      Expr::Try(inner) => {
        let operand = self.infer(*inner, None);
        (Type::result(operand, Type::extern_()), false)
      },
      Expr::Await(inner) => {
        let operand = self.infer(*inner, None);
        (self.await_result(&operand), false)
      },
      Expr::Return(value) => {
        self.infer_return(*value);
        (Type::never(), true)
      },
      Expr::Break | Expr::Continue => (Type::never(), true),
      Expr::Member { object, name } => {
        let object_ty = self.infer(*object, None);
        (self.member_result(&object_ty, name), false)
      },
      Expr::Call { callee, args } => {
        let result = self.infer_call(id, *callee, args);
        (result, false)
      },
      Expr::Closure {
        params,
        return_type,
        body,
      } => {
        let ty = self.infer_closure(id, params, *return_type, *body, expected);
        (ty, true)
      },
      Expr::Block { statements, tail } => self.infer_block(statements, *tail, expected),
      // The simple shapes above are handled by `infer_simple`;
      // this arm keeps the match exhaustive (and covers Unsupported).
      _ => (Type::extern_(), true),
    }
  }

  /// The simple expression shapes, split out of `infer_inner` (which is
  /// a dispatch match) to keep each function navigable.
  fn infer_simple(&mut self, expr: &Expr, expected: Option<&Type>) -> Option<(Type, bool)> {
    let result = match expr {
      Expr::Binary { op, left, right } => {
        let left_ty = self.infer(*left, None);
        let right_ty = self.infer(*right, None);
        (
          self.binary_result(*op, &left_ty, &right_ty, *right, *left, true),
          false,
        )
      },
      Expr::Unary { op, arg } => {
        let arg_ty = self.infer(*arg, None);
        let result = self.unary_result(*op, &arg_ty, *arg);
        (result, false)
      },
      Expr::Range { start, end, .. } => {
        let _ = self.infer(*start, None);
        let _ = self.infer(*end, None);
        (Type::extern_(), true)
      },
      Expr::Spread(inner) => {
        let ty = self.infer(*inner, None);
        (ty, false)
      },
      Expr::Index { object, index } => {
        let object_ty = self.infer(*object, None);
        let index_ty = self.infer(*index, None);
        let result = self.index_result(&object_ty, &index_ty, *index);
        (result, false)
      },
      Expr::Unsafe(inner) => {
        let ty = self.infer(*inner, expected);
        (ty, true)
      },
      _ => return None,
    };
    Some(result)
  }

  fn infer_array(&mut self, elems: &[ExprId], expected: Option<&Type>) -> (Type, bool) {
    let expected_elem = expected.and_then(|ty| match self.resolve(ty).data() {
      TypeData::Array(elem) => Some((**elem).clone()),
      _ => None,
    });
    let mut joined: Option<Type> = None;
    for elem_id in elems {
      let elem = self.body.exprs.get(elem_id.index()).cloned();
      let elem_ty = match &elem {
        Some(Expr::Spread(inner)) => {
          let spread_ty = self.infer(*inner, None);
          self.iter_elem_type(&spread_ty)
        },
        _ => self.infer(*elem_id, expected_elem.as_ref()),
      };
      joined = Some(joined.map_or_else(
        || elem_ty.clone(),
        |current| self.join_types(&current, &elem_ty),
      ));
    }
    let handled = expected_elem.is_some();
    let elem_ty = expected_elem.unwrap_or_else(|| joined.unwrap_or_else(|| self.fresh()));
    (Type::array(elem_ty), handled)
  }

  fn infer_tuple(&mut self, elems: &[ExprId], expected: Option<&Type>) -> (Type, bool) {
    let expected_tuple = expected.and_then(|ty| match &self.resolve(ty).data() {
      TypeData::Tuple(elems) => Some(elems.clone()),
      _ => None,
    });
    let mut lowered = Vec::new();
    for (index, elem_id) in elems.iter().enumerate() {
      let elem_expected = expected_tuple
        .as_ref()
        .and_then(|elems| elems.get(index).cloned());
      lowered.push(self.infer(*elem_id, elem_expected.as_ref()));
    }
    (Type::tuple(lowered), expected_tuple.is_some())
  }

  fn infer_if(
    &mut self,
    condition: &IfCondition,
    then_branch: ExprId,
    else_branch: Option<ExprId>,
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let mut result: Option<Type> = None;
    match condition {
      IfCondition::Expr(cond) => {
        let cond_ty = self.infer(*cond, None);
        self.check_bool(*cond, &cond_ty);
      },
      IfCondition::Let { pattern, value } => {
        let subject = self.infer(*value, None);
        self.scopes.push(BTreeMap::new());
        self.bind_pattern(*pattern, subject);
        let then_ty = self.infer(then_branch, expected);
        self.scopes.pop();
        result = Some(then_ty);
      },
    }
    if result.is_none() {
      let then_ty = self.infer(then_branch, expected);
      result = Some(then_ty);
    }
    if let Some(else_id) = else_branch {
      let else_ty = self.infer(else_id, expected);
      let then_ty = result.unwrap_or_else(Type::unit);
      result = Some(self.join_types(&then_ty, &else_ty));
    }
    (result.unwrap_or_else(Type::unit), expected.is_some())
  }

  fn infer_match(
    &mut self,
    subject: ExprId,
    arms: &[togi_hir::MatchArm],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let subject_ty = self.infer(subject, None);
    let mut joined: Option<Type> = None;
    for arm in arms {
      self.scopes.push(BTreeMap::new());
      self.bind_pattern(arm.pattern, subject_ty.clone());
      if let Some(guard) = arm.guard {
        let guard_ty = self.infer(guard, None);
        self.check_bool(guard, &guard_ty);
      }
      let body_ty = self.infer(arm.body, expected);
      self.scopes.pop();
      joined = Some(joined.map_or_else(
        || body_ty.clone(),
        |current| self.join_types(&current, &body_ty),
      ));
    }
    (joined.unwrap_or_else(Type::unit), expected.is_some())
  }

  fn check_bool(&mut self, at_id: ExprId, ty: &Type) {
    let pruned = self.resolve(ty);
    match pruned.data() {
      TypeData::Bool | TypeData::Extern | TypeData::Unknown => {},
      TypeData::Var(id) => {
        let id = *id;
        let bool_ty = Type::bool_();
        let _ = self.bind_var(id, &bool_ty);
      },
      _ => {
        let bool_ty = Type::bool_();
        self.mismatch(IssueAt::Expr(at_id), &bool_ty, ty);
      },
    }
  }

  fn index_result(&mut self, object_ty: &Type, index_ty: &Type, index_id: ExprId) -> Type {
    let pruned = self.resolve(object_ty);
    match pruned.data() {
      TypeData::Array(elem) => {
        self.check_int(index_id, index_ty);
        (**elem).clone()
      },
      TypeData::Tuple(elems) => {
        self.check_int(index_id, index_ty);
        let elems = elems.clone();
        match self.body.exprs.get(index_id.index()) {
          Some(Expr::NumberLiteral(text)) => {
            let clean: String = text.chars().filter(|ch| *ch != '_').collect();
            clean
              .parse::<usize>()
              .ok()
              .and_then(|index| elems.get(index).cloned())
              .unwrap_or_else(Type::extern_)
          },
          _ => Type::extern_(),
        }
      },
      TypeData::Str => Type::string(),
      TypeData::Map(_, value) => (**value).clone(),
      TypeData::Record { fields, .. } => {
        let fields = fields.clone();
        match self.body.exprs.get(index_id.index()) {
          Some(Expr::StringLiteral(key)) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map_or_else(Type::extern_, |(_, ty)| ty.clone()),
          _ => Type::extern_(),
        }
      },
      TypeData::Var(id) => {
        let id = *id;
        let elem = self.fresh();
        let array_ty = Type::array(elem.clone());
        let _ = self.bind_var(id, &array_ty);
        elem
      },
      _ => Type::extern_(),
    }
  }

  fn member_result(&mut self, object_ty: &Type, name: &str) -> Type {
    let pruned = self.resolve(object_ty);
    match pruned.data() {
      TypeData::Array(_) | TypeData::Str =>
        if name == "length" {
          Type::int()
        } else {
          Type::extern_()
        },
      TypeData::Map(..) | TypeData::Set(_) =>
        if name == "size" {
          Type::int()
        } else {
          Type::extern_()
        },
      TypeData::Record { fields, .. } => fields
        .iter()
        .find(|(field_name, _)| field_name == name)
        .map_or_else(Type::extern_, |(_, ty)| ty.clone()),
      TypeData::Nominal { decl, args, .. } => {
        let (decl, args) = (decl.clone(), args.clone());
        if decl.module == "core" && decl.name == "Result" {
          return match name {
            "ok" | "isOk" | "isErr" => Type::bool_(),
            "value" => args.first().cloned().unwrap_or_else(Type::unknown),
            "error" => args.get(1).cloned().unwrap_or_else(Type::unknown),
            _ => Type::extern_(),
          };
        }
        if decl.module == "core" && decl.name == "Option" {
          return match name {
            "isSome" | "isNone" => Type::bool_(),
            _ => Type::extern_(),
          };
        }
        // A struct field, an enum variant field, or the tag: search the
        // declaration (later tickets strip this to the matched variant).
        if let Some(record) = self.nominal_as_record(&pruned)
          && let TypeData::Record { fields, .. } = record.data()
          && let Some((_, ty)) = fields.iter().find(|(field_name, _)| field_name == name)
        {
          return ty.clone();
        }
        self
          .nominal_field(&pruned, name)
          .unwrap_or_else(Type::extern_)
      },
      _ => Type::extern_(),
    }
  }

  fn nominal_field(&mut self, ty: &Type, name: &str) -> Option<Type> {
    let (decl, args) = match ty.data() {
      TypeData::Nominal { decl, args, .. } => (decl.clone(), args.clone()),
      _ => return None,
    };
    let file = togi_db::package_file(self.db, self.package, decl.module.clone())?;
    let tree = togi_hir::module_item_tree(self.db, file);
    let origin = local_decl(&tree, file, &decl.name)?;
    if origin.kind != crate::signatures::DeclKind::Enum {
      return None;
    }
    let enums = enum_variants(self.db, self.package, file, origin.item);
    if enums.tag == name {
      return Some(Type::string());
    }
    let map = self.instantiate_fields(&enums.owner, &enums.generic_params, &args);
    for variant in &enums.variants {
      for field in &variant.fields {
        if field.name.as_deref() == Some(name) {
          return Some(Self::subst_params(&map, &field.ty));
        }
      }
      if variant.fields.len() == 1 && variant.fields[0].name.is_none() && name == "value" {
        return Some(Self::subst_params(&map, &variant.fields[0].ty));
      }
    }
    None
  }

  fn infer_record(
    &mut self,
    _id: ExprId,
    fields: &[RecordField],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let expected_record = expected.and_then(|ty| {
      let pruned = self.resolve(ty);
      match pruned.data() {
        TypeData::Record { .. } => Some(pruned),
        TypeData::Nominal { .. } => self.nominal_as_record(&pruned),
        _ => None,
      }
    });
    let is_record_expected = matches!(
      expected.as_ref().map(|ty| self.prune(ty)),
      Some(ref ty) if matches!(ty.data(), TypeData::Record { .. })
    );
    let expected_fields: BTreeMap<String, Type> = expected_record
      .as_ref()
      .and_then(|ty| match ty.data() {
        TypeData::Record { fields, .. } => Some(
          fields
            .iter()
            .map(|(name, field_ty)| (name.clone(), field_ty.clone()))
            .collect(),
        ),
        _ => None,
      })
      .unwrap_or_default();
    let mut lowered: Vec<(String, Type)> = Vec::new();
    for field in fields {
      match field {
        RecordField::Field { key, value } => {
          let field_expected = expected_fields.get(key).cloned();
          if let Some(expected_ty) = &field_expected {
            let _ = self.infer(*value, Some(expected_ty));
          } else {
            if is_record_expected {
              self.issues.push(TypeIssue::new(
                EXCESS_FIELD_CODE,
                format!("unknown field `{key}` in record literal"),
                IssueAt::Expr(*value),
              ));
            }
            let _ = self.infer(*value, None);
          }
          if let Some((_, existing)) = lowered.iter_mut().find(|(name, _)| name == key) {
            *existing = self
              .expr_types
              .get(value)
              .cloned()
              .unwrap_or_else(Type::unknown);
          } else {
            lowered.push((
              key.clone(),
              self
                .expr_types
                .get(value)
                .cloned()
                .unwrap_or_else(Type::unknown),
            ));
          }
        },
        RecordField::Spread(spread_id) => {
          let _ = self.infer(*spread_id, None);
        },
      }
    }
    (Type::record(lowered), expected_record.is_some())
  }

  fn infer_closure(
    &mut self,
    id: ExprId,
    params: &[togi_hir::Param],
    return_type: Option<HirTypeId>,
    body_id: ExprId,
    expected: Option<&Type>,
  ) -> Type {
    let expected_fn = expected.and_then(|ty| {
      let pruned = self.resolve(ty);
      match pruned.data().clone() {
        TypeData::Function { params, ret, .. } => Some((params, (*ret).clone())),
        _ => None,
      }
    });
    let mut scope: BTreeMap<String, Type> = BTreeMap::new();
    let mut param_tys: Vec<Type> = Vec::new();
    for (index, param) in params.iter().enumerate() {
      let ty = if let Some(ty_id) = param.ty {
        self.body_type(ty_id, true, IssueAt::ClosureParam {
          expr: id,
          index: u16::try_from(index).unwrap_or(u16::MAX),
        })
      } else if let Some((expected_params, _)) = &expected_fn
        && let Some(ty) = expected_params.get(index)
      {
        ty.clone()
      } else {
        self.fresh()
      };
      scope.insert(param.name.clone(), ty.clone());
      param_tys.push(ty);
    }
    let annotated_ret = return_type
      .map(|ty_id| self.body_type(ty_id, false, IssueAt::ClosureParam { expr: id, index: 0 }));
    let ret_ty = annotated_ret
      .clone()
      .or_else(|| expected_fn.as_ref().map(|(_, ret)| ret.clone()))
      .unwrap_or_else(|| self.fresh());
    self.scopes.push(scope);
    self.return_stack.push(ret_ty.clone());
    if annotated_ret.is_some() || expected_fn.is_some() {
      let _ = self.infer(body_id, Some(&ret_ty));
    } else {
      let body_ty = self.infer(body_id, None);
      let _ = self.assignable(&ret_ty, &body_ty);
    }
    self.return_stack.pop();
    self.scopes.pop();
    Type::function(param_tys, ret_ty)
  }

  fn infer_pipe(&mut self, left: ExprId, right: ExprId) -> Type {
    let right_expr = self.body.exprs.get(right.index()).cloned();
    if let Some(Expr::Call { callee, args }) = right_expr {
      let mut arg_refs = vec![ArgRef {
        expr: left,
        named: None,
        spread: false,
      }];
      for arg in &args {
        arg_refs.push(match arg {
          CallArg::Positional(id) => ArgRef {
            expr: *id,
            named: None,
            spread: false,
          },
          CallArg::Named { key, value: _ } => ArgRef {
            expr: match arg {
              CallArg::Named { value, .. } => *value,
              _ => left,
            },
            named: Some(key.clone()),
            spread: false,
          },
          CallArg::Spread(id) => ArgRef {
            expr: *id,
            named: None,
            spread: true,
          },
        });
      }
      return self.apply_call(right, callee, &arg_refs);
    }
    let arg_refs = [ArgRef {
      expr: left,
      named: None,
      spread: false,
    }];
    self.apply_call(right, right, &arg_refs)
  }

  fn infer_call(&mut self, call_id: ExprId, callee: ExprId, args: &[CallArg]) -> Type {
    let arg_refs: Vec<ArgRef> = args
      .iter()
      .map(|arg| match arg {
        CallArg::Positional(id) => ArgRef {
          expr: *id,
          named: None,
          spread: false,
        },
        CallArg::Named { key, value } => ArgRef {
          expr: *value,
          named: Some(key.clone()),
          spread: false,
        },
        CallArg::Spread(id) => ArgRef {
          expr: *id,
          named: None,
          spread: true,
        },
      })
      .collect();
    self.apply_call(call_id, callee, &arg_refs)
  }

  fn apply_call(&mut self, call_id: ExprId, callee: ExprId, arg_refs: &[ArgRef]) -> Type {
    if let Some(ResolvedExpr::Constructor(target)) = self.resolved_exprs.get(&callee).cloned() {
      let segments = self.path_segments(callee);
      return self.constructor_call(&target, &segments, arg_refs, None);
    }
    if let Some(ResolvedExpr::Never(_)) = self.resolved_exprs.get(&callee) {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::never();
    }
    // A pipe reuses this with the left value already inferred; a plain
    // call infers the callee here.
    let callee_ty = self.infer(callee, None);
    self.apply_function(call_id, callee, &callee_ty, arg_refs)
  }

  fn apply_function(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    callee_ty: &Type,
    arg_refs: &[ArgRef],
  ) -> Type {
    let pruned = self.resolve(callee_ty);
    match pruned.data().clone() {
      TypeData::Function { params, ret, .. } => {
        let has_spread = arg_refs.iter().any(|arg| arg.spread);
        if !has_spread && params.len() != arg_refs.len() {
          self.issues.push(TypeIssue::new(
            TYPE_MISMATCH_CODE,
            format!(
              "expected {} arguments, found {}",
              params.len(),
              arg_refs.len()
            ),
            IssueAt::Expr(call_id),
          ));
        }
        for (index, arg) in arg_refs.iter().enumerate() {
          if arg.spread {
            let _ = self.infer(arg.expr, None);
          } else if let Some(expected) = params.get(index) {
            let expected = expected.clone();
            self.infer(arg.expr, Some(&expected));
          } else {
            let _ = self.infer(arg.expr, None);
          }
        }
        (*ret).clone()
      },
      TypeData::Var(id) => {
        let params: Vec<Type> = arg_refs.iter().map(|_| self.fresh()).collect();
        let ret = self.fresh();
        let fn_ty = Type::function(params, ret.clone());
        let _ = self.bind_var(id, &fn_ty);
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        ret
      },
      TypeData::Extern | TypeData::Unknown => {
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        Type::extern_()
      },
      _ => {
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!("expected a function, found {}", pruned.print_abbreviated()),
          IssueAt::Expr(callee),
        ));
        Type::extern_()
      },
    }
  }

  fn constructor_call(
    &mut self,
    target: &ConstructorTarget,
    segments: &[String],
    args: &[ArgRef],
    expected: Option<&Type>,
  ) -> Type {
    match target.kind {
      ConstructorKind::Some => {
        let value_ty = if let Some(ty) = expected.and_then(Type::option_inner) {
          match args.first() {
            Some(arg) => self.infer(arg.expr, Some(&ty)),
            None => ty,
          }
        } else {
          match args.first() {
            Some(arg) => {
              let expr_id = arg.expr;
              self.infer(expr_id, None)
            },
            None => self.fresh(),
          }
        };
        for extra in args.iter().skip(1) {
          let _ = self.infer(extra.expr, None);
        }
        Type::option(value_ty)
      },
      ConstructorKind::None => {
        for arg in args {
          let _ = self.infer(arg.expr, None);
        }
        expected
          .and_then(Type::option_inner)
          .map_or_else(|| Type::option(self.fresh()), Type::option)
      },
      ConstructorKind::Ok => {
        let (value_ty, _) = expected
          .and_then(Type::result_args)
          .unwrap_or_else(|| (self.fresh(), self.fresh()));
        let checked = match args.first() {
          Some(arg) => self.infer(arg.expr, Some(&value_ty)),
          None => value_ty,
        };
        let err_ty = expected
          .and_then(Type::result_args)
          .map_or_else(|| self.fresh(), |(_, err)| err);
        Type::result(checked, err_ty)
      },
      ConstructorKind::Err => {
        let err_ty = expected
          .and_then(Type::result_args)
          .map_or_else(|| self.fresh(), |(_, err)| err);
        let checked = match args.first() {
          Some(arg) => self.infer(arg.expr, Some(&err_ty)),
          None => err_ty,
        };
        let ok_ty = expected
          .and_then(Type::result_args)
          .map_or_else(|| self.fresh(), |(ok, _)| ok);
        Type::result(ok_ty, checked)
      },
      ConstructorKind::Struct | ConstructorKind::Variant =>
        self.constructor_nominal_call(target, segments, args, expected),
    }
  }

  fn constructor_nominal_call(
    &mut self,
    target: &ConstructorTarget,
    segments: &[String],
    args: &[ArgRef],
    expected: Option<&Type>,
  ) -> Type {
    let is_variant = target.kind == ConstructorKind::Variant;
    let origin = self.constructor_origin(target, segments);
    let Some(origin) = origin else {
      for arg in args {
        let _ = self.infer(arg.expr, None);
      }
      let name = if is_variant {
        target.enum_name.clone()
      } else {
        target.name.clone()
      };
      return Type::nominal(
        crate::ty::DeclKey::new(self.file.path(self.db).to_owned(), name),
        Vec::new(),
      );
    };
    let decl = decl_key_of(self.db, origin);
    let expected_args: Vec<Type> = match &expected {
      Some(ty) if ty.nominal_decl() == Some(&decl) => match ty.data() {
        TypeData::Nominal { args, .. } => args.clone(),
        _ => Vec::new(),
      },
      _ => Vec::new(),
    };
    let variant_name = if is_variant {
      Some(target.name.as_str())
    } else {
      None
    };
    let (fields, map) = self.constructor_fields(origin, variant_name, &expected_args);
    let nominal_ty = {
      let args_for_nominal: Vec<Type> = map
        .iter()
        .map(|((_, index), ty)| (*index, ty.clone()))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect();
      Type::nominal(decl.clone(), args_for_nominal)
    };
    let result_ty = match &expected {
      Some(ty) if ty.nominal_decl() == Some(&decl) => (*ty).clone(),
      _ => nominal_ty,
    };
    let mut positional = 0_usize;
    for arg in args {
      if arg.spread {
        let _ = self.infer(arg.expr, None);
        continue;
      }
      let field_ty = self.constructor_field_type(&fields, positional, arg);
      match field_ty {
        Some(field_ty) => {
          self.infer(arg.expr, Some(&field_ty));
        },
        None => {
          let _ = self.infer(arg.expr, None);
        },
      }
      positional += 1;
    }
    result_ty
  }

  fn constructor_field_type(
    &self,
    fields: &[FieldSig],
    positional: usize,
    arg: &ArgRef,
  ) -> Option<Type> {
    if let Some(key) = &arg.named
      && let Some(field) = fields
        .iter()
        .find(|field| field.name.as_deref() == Some(key.as_str()))
    {
      return Some(field.ty.clone());
    }
    // Punning: a bare name matching a multi-field field names it.
    match self.body.exprs.get(arg.expr.index()) {
      Some(Expr::Name(name)) if fields.len() > 1 => {
        if let Some(field) = fields
          .iter()
          .find(|field| field.name.as_deref() == Some(name.as_str()))
        {
          return Some(field.ty.clone());
        }
      },
      _ => {},
    }
    fields.get(positional).map(|field| field.ty.clone())
  }

  fn constructor_value_type(
    &mut self,
    target: &ConstructorTarget,
    segments: &[String],
    _expected: Option<&Type>,
  ) -> Type {
    match target.kind {
      ConstructorKind::Some => {
        let value = self.fresh();
        Type::function(vec![value.clone()], Type::option(value))
      },
      ConstructorKind::None => Type::option(self.fresh()),
      ConstructorKind::Ok => {
        let value = self.fresh();
        Type::function(vec![value.clone()], Type::result(value, self.fresh()))
      },
      ConstructorKind::Err => {
        let err = self.fresh();
        Type::function(vec![err.clone()], Type::result(self.fresh(), err))
      },
      ConstructorKind::Struct | ConstructorKind::Variant => {
        let is_variant = target.kind == ConstructorKind::Variant;
        let Some(origin) = self.constructor_origin(target, segments) else {
          let name = if is_variant {
            target.enum_name.clone()
          } else {
            target.name.clone()
          };
          let nominal = Type::nominal(
            crate::ty::DeclKey::new(self.file.path(self.db).to_owned(), name),
            Vec::new(),
          );
          if target.fields.is_empty() {
            return nominal;
          }
          let params = target
            .fields
            .iter()
            .map(|_| self.fresh())
            .collect::<Vec<_>>();
          return Type::function(params, nominal);
        };
        let decl = decl_key_of(self.db, origin);
        let variant_name = if is_variant {
          Some(target.name.as_str())
        } else {
          None
        };
        let (fields, map) = self.constructor_fields(origin, variant_name, &[]);
        let nominal_args: Vec<Type> = map
          .iter()
          .map(|((_, index), ty)| (*index, ty.clone()))
          .collect::<BTreeMap<_, _>>()
          .into_values()
          .collect();
        let nominal = Type::nominal(decl, nominal_args);
        if fields.is_empty() {
          return nominal;
        }
        Type::function(
          fields.iter().map(|field| field.ty.clone()).collect(),
          nominal,
        )
      },
    }
  }

  fn infer_template(&mut self, exprs: &[ExprId]) -> Type {
    for expr_id in exprs {
      let _ = self.infer(*expr_id, None);
    }
    Type::string()
  }

  fn infer_new(&mut self, callee: ExprId, args: &[ExprId]) -> Type {
    let _ = self.infer(callee, None);
    for arg in args {
      let _ = self.infer(*arg, None);
    }
    Type::extern_()
  }

  fn await_result(&mut self, operand: &Type) -> Type {
    match self.resolve(operand).data().clone() {
      TypeData::Promise(inner_ty) => (*inner_ty).clone(),
      TypeData::Extern => Type::extern_(),
      TypeData::Var(id) => {
        let inner = self.fresh();
        let promise_ty = Type::promise(inner.clone());
        let _ = self.bind_var(id, &promise_ty);
        inner
      },
      _ => operand.clone(),
    }
  }

  fn infer_block(
    &mut self,
    statements: &[Statement],
    tail: Option<ExprId>,
    expected: Option<&Type>,
  ) -> (Type, bool) {
    self.scopes.push(BTreeMap::new());
    for statement in statements {
      self.process_statement(statement);
    }
    let result = tail.map_or_else(Type::unit, |tail_id| self.infer(tail_id, expected));
    self.scopes.pop();
    (result, expected.is_some())
  }

  fn propagate_result(&mut self, operand: &Type) -> Type {
    let pruned = self.resolve(operand);
    if let Some(inner) = pruned.option_inner() {
      return inner;
    }
    if let Some((ok, _)) = pruned.result_args() {
      return ok;
    }
    if let TypeData::Var(id) = pruned.data() {
      // An unknown operand is read as an `Option` of a fresh inner type
      // (the common case this round); the inner variable is distinct
      // from the operand variable so using the unwrapped value does
      // not rebind the operand itself.
      let id = *id;
      let inner = self.fresh();
      let option_ty = Type::option(inner.clone());
      let _ = self.bind_var(id, &option_ty);
      return inner;
    }
    pruned
  }

  fn unary_result(&mut self, op: UnaryOp, operand: &Type, at_id: ExprId) -> Type {
    let pruned = self.resolve(operand);
    match op {
      UnaryOp::Not => {
        self.check_bool(at_id, operand);
        Type::bool_()
      },
      UnaryOp::Negate | UnaryOp::Plus => match pruned.data() {
        TypeData::Int | TypeData::Number | TypeData::BigInt => pruned.clone(),
        TypeData::Extern => Type::extern_(),
        TypeData::Var(id) => {
          let id = *id;
          let int_ty = Type::int();
          let _ = self.bind_var(id, &int_ty);
          int_ty
        },
        _ => pruned,
      },
    }
  }

  fn binary_result(
    &mut self,
    op: BinaryOp,
    left: &Type,
    right: &Type,
    right_id: ExprId,
    left_id: ExprId,
    diagnose: bool,
  ) -> Type {
    let left_pruned = self.resolve(left);
    let right_pruned = self.resolve(right);
    match op {
      BinaryOp::And | BinaryOp::Or => {
        self.check_bool(left_id, left);
        self.check_bool(right_id, right);
        Type::bool_()
      },
      BinaryOp::Equal | BinaryOp::NotEqual => Type::bool_(),
      BinaryOp::LessThan
      | BinaryOp::GreaterThan
      | BinaryOp::LessOrEqual
      | BinaryOp::GreaterOrEqual => {
        if diagnose {
          self.check_comparable(left, right, right_id);
        }
        Type::bool_()
      },
      arithmetic @ (BinaryOp::Add
      | BinaryOp::Subtract
      | BinaryOp::Multiply
      | BinaryOp::Divide
      | BinaryOp::Remainder
      | BinaryOp::Power) => self.arithmetic_result(
        arithmetic,
        &left_pruned,
        &right_pruned,
        left_id,
        right_id,
        diagnose,
      ),
    }
  }

  fn check_comparable(&mut self, left: &Type, right: &Type, right_id: ExprId) {
    let left_pruned = self.resolve(left);
    let right_pruned = self.resolve(right);
    let numeric = |ty: &Type| {
      matches!(
        ty.data(),
        TypeData::Int | TypeData::Number | TypeData::BigInt
      )
    };
    if left_pruned.is_extern() || right_pruned.is_extern() {
      return;
    }
    if numeric(&left_pruned) && numeric(&right_pruned) {
      return;
    }
    if matches!(left_pruned.data(), TypeData::Str) && matches!(right_pruned.data(), TypeData::Str) {
      return;
    }
    if matches!(left_pruned.data(), TypeData::Var(_))
      || matches!(right_pruned.data(), TypeData::Var(_))
    {
      return;
    }
    if left_pruned.is_unknown() || right_pruned.is_unknown() {
      return;
    }
    if left_pruned.data() == right_pruned.data() {
      return;
    }
    self.mismatch(IssueAt::Expr(right_id), &left_pruned, &right_pruned);
  }

  fn type_class(ty: &Type) -> &'static str {
    match ty.data() {
      TypeData::Int => "Int",
      TypeData::Number => "Number",
      TypeData::BigInt => "BigInt",
      TypeData::Str => "String",
      TypeData::Bool => "Bool",
      TypeData::Var(_) => "var",
      TypeData::Extern => "Extern",
      TypeData::Unknown => "Unknown",
      TypeData::Never => "Never",
      _ => "other",
    }
  }

  fn arithmetic_result(
    &mut self,
    op: BinaryOp,
    left: &Type,
    right: &Type,
    left_id: ExprId,
    right_id: ExprId,
    diagnose: bool,
  ) -> Type {
    let is_var = |ty: &Type| matches!(ty.data(), TypeData::Var(_));
    let var_id = |ty: &Type| match ty.data() {
      TypeData::Var(id) => Some(*id),
      _ => None,
    };
    if left.is_extern() || right.is_extern() {
      return Type::extern_();
    }
    if left.is_never() || right.is_never() {
      return Type::never();
    }
    // String concatenation with `+`.
    if op == BinaryOp::Add
      && (matches!(left.data(), TypeData::Str) || matches!(right.data(), TypeData::Str))
    {
      if let Some(id) = var_id(left) {
        let string_ty = Type::string();
        let _ = self.bind_var(id, &string_ty);
      }
      if let Some(id) = var_id(right) {
        let string_ty = Type::string();
        let _ = self.bind_var(id, &string_ty);
      }
      return Type::string();
    }
    let (left_class, right_class) = (Self::type_class(left), Self::type_class(right));
    // Bind a lone variable to the other operand's kind (or `Int`).
    if is_var(left) && !is_var(right) {
      let target = match right_class {
        "Number" => Type::number(),
        "BigInt" => Type::big_int(),
        _ => Type::int(),
      };
      if let Some(id) = var_id(left) {
        let _ = self.bind_var(id, &target);
      }
      return Self::arithmetic_with_kind(op, right_class);
    }
    if is_var(right) && !is_var(left) {
      let target = match left_class {
        "Number" => Type::number(),
        "BigInt" => Type::big_int(),
        _ => Type::int(),
      };
      if let Some(id) = var_id(right) {
        let _ = self.bind_var(id, &target);
      }
      return Self::arithmetic_with_kind(op, left_class);
    }
    if is_var(left) && is_var(right) {
      let int_ty = Type::int();
      if let Some(id) = var_id(left) {
        let _ = self.bind_var(id, &int_ty);
      }
      if let Some(id) = var_id(right) {
        let _ = self.bind_var(id, &int_ty);
      }
      return Self::arithmetic_with_kind(op, "Int");
    }
    self.arithmetic_concrete(op, left, right, (left_id, right_id), diagnose)
  }

  fn arithmetic_concrete(
    &mut self,
    op: BinaryOp,
    left: &Type,
    right: &Type,
    ids: (ExprId, ExprId),
    diagnose: bool,
  ) -> Type {
    let (left_id, right_id) = ids;
    let (left_class, right_class) = (Self::type_class(left), Self::type_class(right));
    let numeric = |kind: &str| matches!(kind, "Int" | "Number" | "BigInt");
    if left_class == "Unknown" || right_class == "Unknown" {
      return Type::extern_();
    }
    if numeric(left_class) && numeric(right_class) {
      if (left_class == "BigInt") != (right_class == "BigInt") {
        if diagnose {
          if left_class == "BigInt" {
            self.mismatch(IssueAt::Expr(right_id), left, right);
          } else {
            self.mismatch(IssueAt::Expr(left_id), right, left);
          }
        }
        return Type::big_int();
      }
      if left_class == "BigInt" {
        return Type::big_int();
      }
      if matches!(op, BinaryOp::Divide | BinaryOp::Power)
        || left_class == "Number"
        || right_class == "Number"
      {
        return Type::number();
      }
      return Type::int();
    }
    if diagnose {
      let number_ty = Type::number();
      if !numeric(left_class) && left_class != "other" {
        self.mismatch(IssueAt::Expr(left_id), &number_ty, left);
      } else if !numeric(right_class) && right_class != "other" {
        self.mismatch(IssueAt::Expr(right_id), &number_ty, left);
      }
    }
    Type::extern_()
  }

  fn arithmetic_with_kind(op: BinaryOp, kind: &str) -> Type {
    match kind {
      "BigInt" => Type::big_int(),
      // A Number operand poisons Int arithmetic to Number (ADR-0017);
      // `/` and `**` always give Number off Int.
      "Number" => Type::number(),
      _ =>
        if matches!(op, BinaryOp::Divide | BinaryOp::Power) {
          Type::number()
        } else {
          Type::int()
        },
    }
  }

  fn record_binding(&mut self, name: &str, ty: Type, at: PatternId) {
    self.bindings.push((name.to_owned(), ty.clone(), at));
    if let Some(scope) = self.scopes.last_mut() {
      scope.insert(name.to_owned(), ty);
    }
  }

  fn bind_pattern(&mut self, id: PatternId, subject: Type) {
    if self.depth > MAX_DEPTH {
      return;
    }
    self.depth += 1;
    self.pattern_types.insert(id, subject.clone());
    let Some(pattern) = self.body.patterns.get(id.index()).cloned() else {
      self.depth -= 1;
      return;
    };
    if let Some(resolved) = self.resolved_patterns.get(&id).cloned() {
      self.bind_resolved_pattern(id, &pattern, &resolved, &subject);
      self.depth -= 1;
      return;
    }
    match &pattern {
      Pattern::Bind { name, .. } | Pattern::Identifier { name, .. } => {
        self.record_binding(name, subject, id);
      },
      Pattern::Wildcard | Pattern::Rest | Pattern::Literal(_) | Pattern::Unsupported { .. } => {},
      Pattern::Tuple(subs) => {
        let elems = self.tuple_elem_types(&subject, subs.len());
        for (sub, elem_ty) in subs.iter().zip(elems) {
          self.bind_pattern(*sub, elem_ty);
        }
      },
      Pattern::Array(elems) => {
        let elem_ty = self.iter_elem_type(&subject);
        for elem in elems {
          match elem {
            togi_hir::ArrayPatternElement::Pattern(sub) => {
              self.bind_pattern(*sub, elem_ty.clone());
            },
            togi_hir::ArrayPatternElement::Rest(Some(sub)) => {
              let array_ty = Type::array(elem_ty.clone());
              self.bind_pattern(*sub, array_ty);
            },
            togi_hir::ArrayPatternElement::Rest(None) => {},
          }
        }
      },
      Pattern::Or(alts) =>
        for alt in alts {
          self.bind_pattern(*alt, subject.clone());
        },
      Pattern::Range { start, end, .. } => {
        self.bind_pattern(*start, subject.clone());
        self.bind_pattern(*end, subject);
      },
      Pattern::Record { fields, .. } =>
        for field in fields {
          let field_ty = self.record_field_type(&subject, &field.key);
          self.bind_pattern(field.pattern, field_ty);
        },
      Pattern::PathVariant { fields, .. } =>
        for field in fields {
          self.bind_pattern(field.pattern, Type::extern_());
        },
    }
    self.depth -= 1;
  }

  fn bind_resolved_pattern(
    &mut self,
    _id: PatternId,
    pattern: &Pattern,
    resolved: &ResolvedPattern,
    subject: &Type,
  ) {
    match resolved {
      ResolvedPattern::Constructor(info) => {
        let target = &info.target;
        let segments = match pattern {
          Pattern::PathVariant { segments, .. } => segments.clone(),
          Pattern::Identifier { name, .. } => vec![name.clone()],
          _ => Vec::new(),
        };
        let expected_args: Vec<Type> = match self.resolve(subject).data() {
          TypeData::Nominal { args, .. } => args.clone(),
          _ => Vec::new(),
        };
        let fields = self
          .constructor_origin(target, &segments)
          .map_or_default(|origin| {
            let variant = (target.kind == ConstructorKind::Variant).then_some(target.name.as_str());
            self.constructor_fields(origin, variant, &expected_args).0
          });
        for field in &info.fields {
          let field_ty = field.key.as_ref().map_or_else(
            || {
              fields
                .first()
                .map_or_else(|| (*subject).clone(), |first| first.ty.clone())
            },
            |key| {
              fields
                .iter()
                .find(|candidate| candidate.name.as_deref() == Some(key.as_str()))
                .map_or_else(
                  || {
                    if fields.len() == 1 && fields[0].name.is_none() {
                      fields[0].ty.clone()
                    } else {
                      Type::extern_()
                    }
                  },
                  |found| found.ty.clone(),
                )
            },
          );
          self.bind_pattern(field.pattern, field_ty);
        }
      },
      ResolvedPattern::TypeTest => {
        if let Pattern::PathVariant {
          segments, fields, ..
        } = pattern
          && let Some(first) = fields.first()
        {
          let bound = match segments.first().map(String::as_str) {
            Some("String") => Type::string(),
            Some("Number") => Type::number(),
            Some("Int") => Type::int(),
            Some("BigInt") => Type::big_int(),
            Some("Bool") => Type::bool_(),
            Some("Array") => Type::array(self.fresh()),
            Some("Map") => Type::map(self.fresh(), self.fresh()),
            Some("Set") => Type::set(self.fresh()),
            _ => Type::extern_(),
          };
          self.bind_pattern(first.pattern, bound);
        }
      },
      ResolvedPattern::NumberConstant(_) => {},
    }
  }

  fn tuple_elem_types(&mut self, subject: &Type, count: usize) -> Vec<Type> {
    let pruned = self.resolve(subject);
    match pruned.data() {
      TypeData::Tuple(elems) => (0 .. count)
        .map(|index| elems.get(index).cloned().unwrap_or_else(Type::extern_))
        .collect(),
      TypeData::Array(elem) => vec![(**elem).clone(); count],
      TypeData::Var(id) => {
        let id = *id;
        let elems: Vec<Type> = (0 .. count).map(|_| self.fresh()).collect();
        let tuple_ty = Type::tuple(elems.clone());
        let _ = self.bind_var(id, &tuple_ty);
        elems
      },
      _ => vec![Type::extern_(); count],
    }
  }

  fn record_field_type(&mut self, subject: &Type, key: &str) -> Type {
    let pruned = self.resolve(subject);
    match pruned.data() {
      TypeData::Record { fields, .. } => fields
        .iter()
        .find(|(name, _)| name == key)
        .map_or_else(Type::extern_, |(_, ty)| ty.clone()),
      TypeData::Nominal { .. } => self
        .nominal_field(&pruned, key)
        .or_else(|| {
          self
            .nominal_as_record(&pruned)
            .and_then(|record| match record.data() {
              TypeData::Record { fields, .. } => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, ty)| ty.clone()),
              _ => None,
            })
        })
        .unwrap_or_else(Type::extern_),
      TypeData::Var(id) => {
        let id = *id;
        let field_ty = self.fresh();
        let row = self.fresh();
        let record_ty = Type::new(TypeData::Record {
          fields: vec![(key.to_owned(), field_ty.clone())],
          tail: match row.data() {
            TypeData::Var(row_id) => RowTail::Var(*row_id),
            _ => RowTail::Open,
          },
        });
        let _ = self.bind_var(id, &record_ty);
        field_ty
      },
      _ => Type::extern_(),
    }
  }
}

#[cfg(test)]
mod tests {
  use salsa::Setter as _;
  use togi_db::{Database, Package, SourceFile};
  use togi_syntax::FileKind;

  use super::{dump_types, infer_body, module_diagnostics};
  use crate::signatures::item_signature;

  fn check(source: &str) -> Vec<String> {
    let db = Database::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    module_diagnostics(&db, package, file)
      .iter()
      .map(|diagnostic| format!("{}: {}", diagnostic.code(), diagnostic.message()))
      .collect()
  }

  #[test]
  fn return_mismatch_is_a_type_error() {
    let diagnostics = check("fn add(a: Int, b: Int) -> String = a + b\n");
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
      diagnostics[0].contains("togi/type-mismatch"),
      "{diagnostics:?}"
    );
    assert!(diagnostics[0].contains("String"), "{diagnostics:?}");
    assert!(diagnostics[0].contains("Int"), "{diagnostics:?}");
  }

  #[test]
  fn annotated_let_mismatch_is_a_type_error() {
    let diagnostics = check("let x: Int = 'a'\n");
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
      diagnostics[0].contains("togi/type-mismatch"),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn missing_annotations_are_errors() {
    let diagnostics = check("fn add(a: Int, b) -> Int = a\n");
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/missing-annotation")),
      "{diagnostics:?}"
    );
    let diagnostics = check("export fn greet(name: String) = 'hi {name}'\n");
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/missing-return-type")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn generic_call_infers_the_argument_type() {
    let source = "fn id<T>(x: T) -> T = x\n\nlet picked = id('a')\n";
    let db = Database::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    let dump = dump_types(&db, package, file);
    assert!(dump.contains("let picked: String"), "{dump}");
  }

  #[test]
  fn dump_shows_inferred_types() {
    let source = "fn double(x: Int) = x * 2\n\nlet y: Int = double(21)\n";
    let db = Database::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    let dump = dump_types(&db, package, file);
    assert!(dump.contains("fn double(x: Int) -> Int"), "{dump}");
    assert!(dump.contains("let y: Int"), "{dump}");
  }

  /// A database that records salsa events, for the incrementality test.
  #[salsa::db]
  #[derive(Clone)]
  struct EventDatabase {
    storage: salsa::Storage<Self>,
    log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
  }

  impl Default for EventDatabase {
    fn default() -> Self {
      let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
      Self {
        storage: salsa::Storage::new(Some(Box::new({
          let log = log.clone();
          move |event| {
            log
              .lock()
              .expect("log lock")
              .push(format!("{:?}", event.kind));
          }
        }))),
        log,
      }
    }
  }

  #[salsa::db]
  impl togi_db::Db for EventDatabase {}

  #[salsa::db]
  impl salsa::Database for EventDatabase {}

  impl EventDatabase {
    fn clear_log(&self) {
      self.log.lock().expect("log lock").clear();
    }

    fn will_execute(&self) -> Vec<String> {
      self
        .log
        .lock()
        .expect("log lock")
        .iter()
        .filter(|entry| entry.contains("WillExecute"))
        .cloned()
        .collect()
    }
  }

  #[test]
  fn body_edit_does_not_reexecute_other_signatures_or_bodies() {
    let source = "fn first(x: Int) -> Int = x + 1\n\nfn second(y: Int) -> Int = y + 2\n";
    let mut db = EventDatabase::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    let tree = togi_hir::module_item_tree(&db, file);
    let first = tree.items[0].id();
    let second = tree.items[1].id();
    assert_eq!(item_signature(&db, package, file, first).name, "first");
    let _ = infer_body(&db, package, file, first);
    assert_eq!(item_signature(&db, package, file, second).name, "second");

    db.clear_log();
    file
      .set_text(&mut db)
      .to("fn first(x: Int) -> Int = x + 1\n\nfn second(y: Int) -> Int = y + 3\n".to_owned());

    assert_eq!(item_signature(&db, package, file, first).name, "first");
    let _ = infer_body(&db, package, file, first);
    let executed = db.will_execute();
    // Neither signature query re-executes (the plain queries read only
    // the position-free item tree, which a body edit leaves equal), and
    // inferring the untouched first body does not re-execute either.
    assert!(
      !executed
        .iter()
        .any(|entry| entry.contains("item_signature")),
      "a signature query re-executed after a body edit: {executed:?}"
    );
    assert!(
      !executed.iter().any(|entry| entry.contains("infer_body")),
      "infer_body re-executed for the untouched item after a body edit: {executed:?}"
    );
  }
}

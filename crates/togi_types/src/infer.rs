//! Bidirectional body inference (tickets 01–02).
//!
//! Covers every expression and statement form: operators (the
//! Int/Number/BigInt/String/Bool rules of ADR-0017 and the strict `==`
//! of ADR-0025), `if`/`match`/blocks unifying branch types, loops,
//! closures with parameters from the expected type, generics with
//! instantiation and turbofish, records (open parameter rows,
//! excess-property checks on fresh literals), arrays/tuples/spread,
//! string interpolation, `Never` expressions, and the built-in
//! `Array`/`String`/`Map`/`Set` member table (anything outside it is
//! `Extern`). Private functions without a return annotation get theirs
//! inferred per strongly connected component of the module's call
//! graph; a cyclic component without annotations is
//! `togi/recursive-inference`. `?` is typed by its operand (with
//! the return-type check deferred until the enclosing return
//! settles), `.try` is `Result<T, Unknown>`, `.await` unwraps
//! `Promise<T>`, and `Option`/`Result` intrinsic methods are
//! recorded for codegen's inline emission (ticket 04); exhaustive
//! matches (ticket 03) likewise. Methods on nominal types remain
//! ticket 05.
//! An unhandled shape synthesizes `Extern` or a fresh variable.
//! `Extern` is
//! assignable to and from everything (the interim JavaScript hole);
//! `Unknown` accepts any argument but fits nothing else (ADR-0004).
//!
//! `infer_body` is position-free like the signature queries: it returns
//! pruned types plus [`TypeIssue`]s keyed by arena IDs, and the rangeful
//! queries below map issues onto CST ranges. A body's inference reuses
//! a callee's inferred return type through the [`fn_return_type`]
//! query, so editing a private body whose inferred return type does
//! not change re-runs no other body's inference, and editing a comment
//! backdates both.

use std::{
  collections::{BTreeMap, BTreeSet},
  fmt::Write as _,
};

use togi_db::{
  AMBIGUOUS_OPERATION_CODE,
  AMBIGUOUS_VARIANT_CODE,
  Db,
  Diagnostic,
  EFFECT_MISMATCH_CODE,
  EFFECT_NAME_CLASH_CODE,
  EXCESS_FIELD_CODE,
  INT_EXPECTED_CODE,
  MISSING_ANNOTATION_CODE,
  MISSING_AWAIT_CODE,
  MISSING_EFFECTS_CODE,
  MISSING_HANDLER_CLAUSE_CODE,
  MISSING_RETURN_TYPE_CODE,
  NEEDLESS_AWAIT_CODE,
  NO_FIELD_CODE,
  NO_METHOD_CODE,
  NON_EXHAUSTIVE_MATCH_CODE,
  Package,
  RECURSIVE_INFERENCE_CODE,
  REFUTABLE_PARAMETER_CODE,
  SourceFile,
  TYPE_MISMATCH_CODE,
  UNHANDLED_EFFECT_CODE,
  UNREACHABLE_ARM_CODE,
  UNRESOLVED_NAME_CODE,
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
  HandlerClause,
  IfCondition,
  Item,
  ItemId,
  JsxAttribute,
  MethodTarget,
  ModuleItemTree,
  OperationTarget,
  Pattern,
  PatternId,
  RecordField,
  ResolvedExpr,
  ResolvedPattern,
  Statement,
  TypeId as HirTypeId,
  UnaryOp,
  VariantPatternField,
  VariantPatternInfo,
};
use togi_syntax::{Fix, TextEdit, TextRange, TextSize};

use crate::{
  signatures::{
    DeclOrigin,
    FieldSig,
    IssueAt,
    LowerCtx,
    MethodDecl,
    TypeIssue,
    body_generics,
    decl_key_of,
    effect_decl,
    enum_variants,
    item_signature,
    local_decl,
    resolve_decl_for_path,
    struct_fields,
    visible_methods_of_decl,
  },
  ty::{DeclKey, EffectApp, EffectRow, EffectVar, RowTail, Type, TypeData},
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
  /// The pruned type of every declared parameter, in declaration order
  /// (the annotation when written, else the type the body determines);
  /// empty for non-function items. Feeds the `togi/missing-annotation`
  /// fix.
  pub param_types: Vec<Type>,
  /// Inference problems, in discovery order.
  pub issues: Vec<TypeIssue>,
  /// The final constructor inference chose for a bare variant name
  /// several enums provide (ADR-0023), by expression. Codegen emits
  /// this choice instead of resolution's first candidate.
  pub expr_ctors: Vec<(ExprId, ConstructorTarget)>,
  /// The final constructor pattern inference chose for such a name,
  /// with field runtime keys assigned against the chosen target.
  pub pattern_ctors: Vec<(PatternId, VariantPatternInfo)>,
  /// `match` expressions proven exhaustive over a concrete type:
  /// codegen drops their runtime `non-exhaustive match` throw.
  /// Matches over `Extern`/`Unknown` (which require a catch-all arm)
  /// are never listed, so their throw stays.
  pub exhaustive_matches: Vec<ExprId>,
  /// How each `?` (propagate) expression was typed, by expression:
  /// codegen emits only the check the operand's type calls for
  /// (`Option` or `Result`); `Dynamic` (an `Extern`/`Unknown`
  /// operand) keeps a runtime shape test.
  pub propagates: Vec<(ExprId, PropagateKind)>,
  /// The intrinsic `Option`/`Result` method each call expression
  /// was typed as, by expression. Codegen emits these inline
  /// (ADR-0014); a call with no entry is an ordinary call.
  pub intrinsic_calls: Vec<(ExprId, IntrinsicCall)>,
  /// For a `Some(…)` construction (call or constructor value), the
  /// payload type `T` of the resulting `Option<T>`: when `T` may be
  /// empty, codegen wraps an empty payload in the next
  /// `togi.none:n` marker (ADR-0015).
  pub some_payloads: Vec<(ExprId, Type)>,
  /// Calls to the built-in `decode::<T>(raw)` (ADR-0009's inline form),
  /// by expression, with the concrete `T` pinned by the turbofish:
  /// codegen lowers each through its codec generator for `T`.
  pub decode_calls: Vec<(ExprId, Type)>,
  /// Calls inference resolved to a method or associated function on
  /// a nominal type, by call expression: codegen emits
  /// `Type$name(receiver, …)` (ADR-0005).
  pub method_calls: Vec<(ExprId, MethodCall)>,
  /// Method expressions used as values (a qualified path
  /// `Shape::area`, or a bound member `shape.area`), by expression.
  pub method_values: Vec<(ExprId, MethodValue)>,
  /// The row of effects this body performs, pruned (concrete effects
  /// plus declared effect parameters; unbound row variables dropped).
  /// `None` only for the provisional cycle value. Feeds the exported
  /// declaration rule and [`fn_effect_row`].
  pub effect_row: Option<EffectRow>,
  /// Expressions codegen still cannot emit: `(expression, unsupported
  /// message)` for each `ctl` operation used as a value (ADR-0016).
  /// Performed or handled `ctl` operations emit as generators
  /// (ADR-0007/0016) and `fn` operations by evidence passing, so they
  /// are not listed. `togi_codegen` turns these into
  /// `togi/unsupported` diagnostics.
  pub effect_uses: Vec<(ExprId, String)>,
  /// For each `handle` expression, its operation clauses' resolved
  /// `(effect name, operation name)` pairs in written order (`return`
  /// clauses excluded): codegen groups clauses by effect name into
  /// the handlers object, and the HIR clause alone does not name its
  /// effect. Only clean, fully resolved handles are recorded.
  pub handle_effects: Vec<(ExprId, Vec<(String, String)>)>,
  /// For each `handle` expression handling at least one `ctl`
  /// operation, its `ctl` clauses' `(effect name, operation name)`
  /// pairs in written order: codegen drives such handles with a
  /// generator trampoline instead of evidence passing (ADR-0016).
  pub ctl_handle_effects: Vec<(ExprId, Vec<(String, String)>)>,
}

/// A call resolved to a user method (ADR-0005), for codegen.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MethodCall {
  /// The JavaScript function name (`Type$name`).
  pub js_name: String,
  /// The declaring module's package-relative path.
  pub module: String,
  /// Whether the method takes `self` (the receiver is explicit in
  /// the emitted call either way).
  pub has_self: bool,
  /// The receiver expression for a dot call (`shape.area()`); `None`
  /// for a qualified call (`Shape::area(shape)`), whose first
  /// argument is the receiver.
  pub receiver: Option<ExprId>,
}

/// A method used as a value, for codegen.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MethodValue {
  /// The JavaScript function name (`Type$name`).
  pub js_name: String,
  /// The declaring module's package-relative path.
  pub module: String,
  /// The bound receiver expression for a member value
  /// (`shape.area`); `None` for a qualified path (`Shape::area`),
  /// which emits as the plain function.
  pub receiver: Option<ExprId>,
  /// The method's explicit parameter count (excluding `self`): a
  /// bound member value forwards exactly this many arguments.
  pub arity: usize,
}

/// Whether a `?` operand is an `Option`, a `Result`, or too opaque
/// (`Extern`/`Unknown`) to tell statically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PropagateKind {
  /// `Option<T>` — `None` returns `undefined` from the enclosing
  /// function.
  Option,
  /// `Result<T, E>` — `Err` returns the whole `Err` object.
  Result,
  /// An `Extern`/`Unknown` operand: codegen tests the runtime
  /// shape (null vs a boolean `ok` field).
  Dynamic,
}

/// An intrinsic `Option`/`Result` method call (ADR-0024's names in
/// camelCase), with the receiver kind inference settled on by the
/// receiver's type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IntrinsicCall {
  /// The method name as written (`.unwrapOr`, `.mapErr`, …).
  pub method: String,
  /// `true` for a `Result` receiver, `false` for an `Option`.
  pub is_result: bool,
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
///
/// Cycle recovery is a safety net, not the mechanism: the call-graph
/// SCC ([`call_graph_sccs`]) already refuses to propagate inferred
/// returns through recursive cycles, but a reference shape the scoped
/// walker and the checker disagree on (arbitrary mutated input) must
/// degrade to an empty body instead of panicking — the robustness
/// property test feeds exactly such inputs through emission.
#[salsa::tracked(
  returns(clone),
  cycle_fn = infer_body_cycle_fn,
  cycle_initial = infer_body_cycle_initial
)]
pub fn infer_body(db: &dyn Db, package: Package, file: SourceFile, item: ItemId) -> BodyTypes {
  let body = togi_hir::function_body(db, file, item);
  let mut checker = Checker::new(db, package, file, item, &body);
  checker.run()
}

/// The provisional body types while a query cycle through this item is
/// being resolved: empty (no types, no issues) until the cycle head
/// computes a real value.
fn infer_body_cycle_initial(
  _db: &dyn Db,
  _id: salsa::Id,
  _last: Option<&BodyTypes>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> BodyTypes {
  BodyTypes::default()
}

/// Accepts the value computed under the provisional cycle input; the
/// iteration converges as soon as it stops changing.
fn infer_body_cycle_fn(
  _db: &dyn Db,
  _cycle: &salsa::Cycle,
  _last: &BodyTypes,
  value: BodyTypes,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> BodyTypes {
  value
}

/// The return type another body should see for `item`: its annotation
/// when written, else (when the item is not in a cyclic component of
/// the module's call graph) its inferred return type. `None` when the
/// type is undiscoverable here — a member of a recursive cycle without
/// an annotation (the body itself reports `togi/recursive-inference`),
/// or a non-function item. Callers instantiate generic parameters and
/// fall back to a fresh variable for `None`, so a cyclic call graph
/// never forms a salsa query cycle through this query.
#[salsa::tracked(
  returns(clone),
  cycle_fn = fn_return_type_cycle_fn,
  cycle_initial = fn_return_type_cycle_initial
)]
pub fn fn_return_type(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  item: ItemId,
) -> Option<Type> {
  let signature = item_signature(db, package, file, item);
  if signature.name.is_empty() {
    return None;
  }
  if let Some(return_type) = &signature.return_type {
    return Some(return_type.clone());
  }
  let index = u32::try_from(item.index()).unwrap_or(u32::MAX);
  let cyclic = call_graph_sccs(db, package, file)
    .iter()
    .any(|(item_index, _, cyclic)| *item_index == index && *cyclic);
  if cyclic {
    return None;
  }
  infer_body(db, package, file, item).return_type
}

/// While a query cycle through this function is being resolved, no
/// return type is discoverable yet (same safety net as
/// [`infer_body_cycle_initial`]).
#[allow(
  clippy::option_option,
  reason = "salsa's cycle_initial signature is fixed"
)]
fn fn_return_type_cycle_initial(
  _db: &dyn Db,
  _id: salsa::Id,
  _last: Option<&Option<Type>>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> Option<Type> {
  None
}

/// Accepts the computed return type once the cycle converges.
#[allow(clippy::ref_option, reason = "salsa's cycle_fn signature is fixed")]
fn fn_return_type_cycle_fn(
  _db: &dyn Db,
  _cycle: &salsa::Cycle,
  _last: &Option<Type>,
  value: Option<Type>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> Option<Type> {
  value
}

/// The effect row another body should see for `item`: its declared
/// row when written, else its inferred performed row (pruned to
/// concrete effects and declared effect parameters). A recursive
/// group shares one row: a cyclic component's row is the union of its
/// members' performed rows, computed SCC-wise by
/// [`compute_scc_rows`] without a query cycle through `infer_body`.
#[salsa::tracked(
  returns(clone),
  cycle_fn = fn_effect_row_cycle_fn,
  cycle_initial = fn_effect_row_cycle_initial
)]
pub fn fn_effect_row(db: &dyn Db, package: Package, file: SourceFile, item: ItemId) -> EffectRow {
  let signature = item_signature(db, package, file, item);
  if signature.name.is_empty() {
    return EffectRow::empty();
  }
  if let Some(row) = &signature.effects {
    return row.clone();
  }
  let index = u32::try_from(item.index()).unwrap_or(u32::MAX);
  let sccs = call_graph_sccs(db, package, file);
  if let Some((component, true)) = sccs
    .iter()
    .find(|(item_index, _, _)| *item_index == index)
    .map(|(_, component, cyclic)| (*component, *cyclic))
  {
    let members: Vec<ItemId> = sccs
      .iter()
      .filter(|(_, member_component, _)| *member_component == component)
      .map(|(item_index, _, _)| ItemId(*item_index))
      .collect();
    return compute_scc_rows(db, package, file, &members)
      .get(&item)
      .cloned()
      .unwrap_or_default();
  }
  infer_body(db, package, file, item)
    .effect_row
    .unwrap_or_default()
}

/// While a query cycle through this function is being resolved, its
/// row is provisionally pure (see [`fn_effect_row_cycle_fn`]).
fn fn_effect_row_cycle_initial(
  _db: &dyn Db,
  _id: salsa::Id,
  _last: Option<&EffectRow>,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> EffectRow {
  EffectRow::empty()
}

/// Accepts the computed row once the cycle converges.
#[allow(clippy::ref_option, reason = "salsa's cycle_fn signature is fixed")]
fn fn_effect_row_cycle_fn(
  _db: &dyn Db,
  _cycle: &salsa::Cycle,
  _last: &EffectRow,
  value: EffectRow,
  _package: Package,
  _file: SourceFile,
  _item: ItemId,
) -> EffectRow {
  value
}

/// The union of two rows (concrete effects and row variables,
/// duplicates collapsed), declaration order preserved.
fn union_rows(a: &EffectRow, b: &EffectRow) -> EffectRow {
  let mut row = a.clone();
  for app in &b.effects {
    if !row.effects.contains(app) {
      row.effects.push(app.clone());
    }
  }
  for var in &b.vars {
    if !row.vars.contains(var) {
      row.vars.push(var.clone());
    }
  }
  row
}

/// The first pair of *different* effects sharing one name in `row`
/// (`(name, first declaration, clashing declaration)`), if any: such
/// a row cannot be an evidence object, which is keyed by effect name
/// (ADR-0007).
fn effect_name_clash(row: &EffectRow) -> Option<(String, DeclKey, DeclKey)> {
  for (index, app) in row.effects.iter().enumerate() {
    if app.is_native() {
      continue;
    }
    if let Some(other) = row.effects[.. index]
      .iter()
      .find(|other| !other.is_native() && other.name == app.name && other.decl != app.decl)
    {
      return Some((app.name.clone(), other.decl.clone(), app.decl.clone()));
    }
  }
  None
}

/// Every function row embedded in `ty` (at any depth), outermost
/// first — for the effect-name-clash scan in [`Checker::run`].
fn collect_function_rows(ty: &Type, out: &mut Vec<EffectRow>) {
  match ty.data() {
    TypeData::Function {
      params,
      ret,
      effects,
    } => {
      out.push(effects.clone());
      for param in params {
        collect_function_rows(param, out);
      }
      collect_function_rows(ret, out);
    },
    TypeData::Record { fields, .. } =>
      for (_, field_ty) in fields {
        collect_function_rows(field_ty, out);
      },
    TypeData::Tuple(elems) | TypeData::Union(elems) =>
      for elem in elems {
        collect_function_rows(elem, out);
      },
    TypeData::Array(elem) | TypeData::Set(elem) => {
      collect_function_rows(elem, out);
    },
    TypeData::Map(key, value) => {
      collect_function_rows(key, out);
      collect_function_rows(value, out);
    },
    TypeData::Promise(elem) => collect_function_rows(elem, out),
    TypeData::Nominal { args, .. } =>
      for arg in args {
        collect_function_rows(arg, out);
      },
    _ => {},
  }
}

/// Computes the shared performed row of a recursive SCC by fixpoint:
/// each member is checked directly (not through the `infer_body`
/// query, so no cycle forms) with the group's current rows as
/// overrides for intra-group calls, until the rows stop growing. A
/// member's declared row, when written, is part of its row.
fn compute_scc_rows(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  members: &[ItemId],
) -> BTreeMap<ItemId, EffectRow> {
  let mut rows: BTreeMap<ItemId, EffectRow> = members
    .iter()
    .map(|member| {
      (
        *member,
        item_signature(db, package, file, *member)
          .effects
          .unwrap_or_default(),
      )
    })
    .collect();
  for _ in 0 ..= members.len() {
    let mut next = rows.clone();
    for member in members {
      let body = togi_hir::function_body(db, file, *member);
      let mut checker = Checker::new(db, package, file, *member, &body);
      checker.scc_overrides = Some(rows.clone());
      let types = checker.run();
      let mut row = types.effect_row.unwrap_or_default();
      if let Some(declared) = &item_signature(db, package, file, *member).effects {
        row = union_rows(&row, declared);
      }
      next.insert(*member, row);
    }
    if next == rows {
      break;
    }
    rows = next;
  }
  rows
}

/// The strongly connected components of a module's name-reference graph
/// (functions and top-level `let`s, by item index): `(item index,
/// component id, is cyclic)`. Cyclic components — mutually recursive
/// functions, usually — cannot have their return types inferred from
/// bodies alone, so [`fn_return_type`] refuses to propagate through
/// them; the bodies report `togi/recursive-inference` instead.
///
/// Edges are name references not shadowed by a local binding, collected
/// by a scoped walk over body arenas (no inference runs here).
#[salsa::tracked(returns(clone))]
pub fn call_graph_sccs(db: &dyn Db, _package: Package, file: SourceFile) -> Vec<(u32, u32, bool)> {
  let tree = togi_hir::module_item_tree(db, file);
  // Nodes: body-bearing items, in item order.
  let nodes: Vec<ItemId> = tree
    .items
    .iter()
    .filter_map(|item| match item {
      Item::Function(_) | Item::TopLevel(_) | Item::ExportDefault(_) => Some(item.id()),
      _ => None,
    })
    .collect();
  let position: BTreeMap<usize, usize> = nodes
    .iter()
    .enumerate()
    .map(|(index, item)| (item.index(), index))
    .collect();
  let targets = name_targets(db, file, &tree);
  let mut edges: Vec<BTreeSet<usize>> = Vec::new();
  for item_id in &nodes {
    let body = togi_hir::function_body(db, file, *item_id);
    let mut bound: BTreeSet<String> = body.params.iter().map(|param| param.name.clone()).collect();
    let mut item_edges: BTreeSet<usize> = BTreeSet::new();
    walk_statements(
      &body,
      &body.statements,
      &mut bound,
      &targets,
      &mut item_edges,
      0,
    );
    if let Some(tail) = body.tail {
      walk_expr(&body, tail, &bound, &targets, &mut item_edges, 0);
    }
    let mapped: BTreeSet<usize> = item_edges
      .iter()
      .filter_map(|index| position.get(index).copied())
      .collect();
    edges.push(mapped);
  }
  let edge_lists: Vec<Vec<usize>> = edges
    .iter()
    .map(|set| set.iter().copied().collect())
    .collect();
  let mut tarjan = Tarjan::new(edge_lists);
  tarjan.run();
  let mut result: Vec<(u32, u32, bool)> = Vec::new();
  for (pos, item) in nodes.iter().enumerate() {
    let component = &tarjan.components[usize::try_from(tarjan.component_of[pos]).unwrap_or(0)];
    let cyclic = component.len() > 1
      || component
        .first()
        .is_some_and(|&member| edges[member].contains(&member));
    result.push((
      u32::try_from(item.index()).unwrap_or(u32::MAX),
      tarjan.component_of[pos],
      cyclic,
    ));
  }
  result
}

/// Name targets for the call graph: functions by name, top-level
/// `let`s by bound name (first definition wins, as in resolution).
fn name_targets(db: &dyn Db, file: SourceFile, tree: &ModuleItemTree) -> BTreeMap<String, usize> {
  let mut targets: BTreeMap<String, usize> = BTreeMap::new();
  for item in &tree.items {
    match item {
      Item::Function(fn_item) => {
        // Methods are referenced qualified (`Type::name`), never by
        // their plain name.
        let key = fn_item.receiver.as_ref().map_or_else(
          || fn_item.name.clone(),
          |receiver| format!("{}::{}", receiver.base_name(), fn_item.name),
        );
        targets.entry(key).or_insert_with(|| fn_item.id.index());
      },
      Item::TopLevel(_) | Item::ExportDefault(_) => {
        let body = togi_hir::function_body(db, file, item.id());
        for statement in &body.statements {
          if let Statement::Let { pattern, .. } = statement {
            for name in pattern_names(&body, *pattern) {
              targets.entry(name).or_insert_with(|| item.id().index());
            }
          }
        }
      },
      _ => {},
    }
  }
  targets
}

/// Tarjan's strongly-connected-components algorithm (recursive;
/// modules are small), over node indices `0..count`.
struct Tarjan {
  edges: Vec<Vec<usize>>,
  index: Vec<Option<u32>>,
  lowlink: Vec<u32>,
  on_stack: Vec<bool>,
  stack: Vec<usize>,
  next: u32,
  component_of: Vec<u32>,
  components: Vec<Vec<usize>>,
}

impl Tarjan {
  fn new(edges: Vec<Vec<usize>>) -> Self {
    let count = edges.len();
    Self {
      edges,
      index: vec![None; count],
      lowlink: vec![0; count],
      on_stack: vec![false; count],
      stack: Vec::new(),
      next: 0,
      component_of: vec![0; count],
      components: Vec::new(),
    }
  }

  fn run(&mut self) {
    for v in 0 .. self.edges.len() {
      if self.index[v].is_none() {
        self.strongconnect(v);
      }
    }
  }

  fn strongconnect(&mut self, v: usize) {
    self.index[v] = Some(self.next);
    self.lowlink[v] = self.next;
    self.next += 1;
    self.stack.push(v);
    self.on_stack[v] = true;
    for &w in &self.edges[v].clone() {
      if self.index[w].is_none() {
        self.strongconnect(w);
        self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
      } else if self.on_stack[w] {
        self.lowlink[v] = self.lowlink[v].min(self.index[w].unwrap_or(u32::MAX));
      }
    }
    if self.lowlink[v] == self.index[v].unwrap_or(u32::MAX) {
      let id = u32::try_from(self.components.len()).unwrap_or(u32::MAX);
      let mut component = Vec::new();
      while let Some(w) = self.stack.pop() {
        self.on_stack[w] = false;
        self.component_of[w] = id;
        component.push(w);
        if w == v {
          break;
        }
      }
      self.components.push(component);
    }
  }
}

/// The names a pattern binds.
fn pattern_names(body: &Body, id: PatternId) -> Vec<String> {
  fn collect(body: &Body, id: PatternId, out: &mut Vec<String>, depth: usize) {
    if depth > MAX_DEPTH {
      return;
    }
    let Some(pattern) = body.patterns.get(id.index()) else {
      return;
    };
    match pattern {
      Pattern::Bind { name, .. } | Pattern::Identifier { name, .. } => out.push(name.clone()),
      Pattern::Tuple(subs) | Pattern::Or(subs) =>
        for sub in subs {
          collect(body, *sub, out, depth + 1);
        },
      Pattern::Array(elems) =>
        for elem in elems {
          match elem {
            togi_hir::ArrayPatternElement::Pattern(sub) => collect(body, *sub, out, depth + 1),
            togi_hir::ArrayPatternElement::Rest(Some(sub)) => {
              collect(body, *sub, out, depth + 1);
            },
            togi_hir::ArrayPatternElement::Rest(None) => {},
          }
        },
      Pattern::Record { fields, .. } =>
        for field in fields {
          collect(body, field.pattern, out, depth + 1);
        },
      Pattern::PathVariant { fields, .. } =>
        for field in fields {
          collect(body, field.pattern, out, depth + 1);
        },
      Pattern::Range { start, end, .. } => {
        collect(body, *start, out, depth + 1);
        collect(body, *end, out, depth + 1);
      },
      Pattern::Wildcard | Pattern::Rest | Pattern::Literal(_) | Pattern::Unsupported { .. } => {},
    }
  }
  let mut names = Vec::new();
  collect(body, id, &mut names, 0);
  names
}

/// Records an edge for an unshadowed reference to a target name.
fn note_reference(
  name: &str,
  bound: &BTreeSet<String>,
  targets: &BTreeMap<String, usize>,
  edges: &mut BTreeSet<usize>,
) {
  let _ = note_reference_found(name, bound, targets, edges);
}

/// Like [`note_reference`], reporting whether a target was found.
fn note_reference_found(
  name: &str,
  bound: &BTreeSet<String>,
  targets: &BTreeMap<String, usize>,
  edges: &mut BTreeSet<usize>,
) -> bool {
  if bound.contains(name) {
    return false;
  }
  targets.get(name).is_some_and(|index| {
    edges.insert(*index);
    true
  })
}

fn walk_statements(
  body: &Body,
  statements: &[Statement],
  bound: &mut BTreeSet<String>,
  targets: &BTreeMap<String, usize>,
  edges: &mut BTreeSet<usize>,
  depth: usize,
) {
  if depth > MAX_DEPTH {
    return;
  }
  // Local `fn` names are hoisted over the whole statement list, so
  // references to them never count as references to an item of the
  // same name (ticket 04).
  for statement in statements {
    if let Statement::LocalFn { name, .. } = statement {
      bound.insert(name.clone());
    }
  }
  for statement in statements {
    match statement {
      Statement::LocalFn { definition, .. } => {
        walk_expr(body, *definition, bound, targets, edges, depth + 1);
      },
      Statement::Let {
        pattern,
        init,
        else_block,
        ..
      } => {
        walk_expr(body, *init, bound, targets, edges, depth + 1);
        if let Some(else_id) = else_block {
          walk_expr(body, *else_id, bound, targets, edges, depth + 1);
        }
        for name in pattern_names(body, *pattern) {
          bound.insert(name);
        }
      },
      Statement::Assign {
        target,
        value,
        operator: _,
      } => {
        walk_expr(body, *target, bound, targets, edges, depth + 1);
        walk_expr(body, *value, bound, targets, edges, depth + 1);
      },
      Statement::Expr(id) => walk_expr(body, *id, bound, targets, edges, depth + 1),
      Statement::Return(value) =>
        if let Some(id) = value {
          walk_expr(body, *id, bound, targets, edges, depth + 1);
        },
      Statement::For {
        pattern,
        iterable,
        body: loop_body,
      } => {
        match iterable {
          ForIterable::Range { start, end, .. } => {
            walk_expr(body, *start, bound, targets, edges, depth + 1);
            walk_expr(body, *end, bound, targets, edges, depth + 1);
          },
          ForIterable::Expr(id) => walk_expr(body, *id, bound, targets, edges, depth + 1),
        }
        let mut inner = bound.clone();
        for name in pattern_names(body, *pattern) {
          inner.insert(name);
        }
        walk_expr(body, *loop_body, &inner, targets, edges, depth + 1);
      },
      Statement::While {
        condition,
        body: loop_body,
      } => {
        let mut inner = bound.clone();
        match condition {
          IfCondition::Expr(id) => walk_expr(body, *id, bound, targets, edges, depth + 1),
          IfCondition::Let { pattern, value } => {
            walk_expr(body, *value, bound, targets, edges, depth + 1);
            for name in pattern_names(body, *pattern) {
              inner.insert(name);
            }
          },
        }
        walk_expr(body, *loop_body, &inner, targets, edges, depth + 1);
      },
      Statement::Break | Statement::Continue | Statement::Unsupported { .. } => {},
    }
  }
}

/// Whether a contract expression uses a form that is never pure
/// (ADR-0029): `.await`, `?`, `.try`, `handle`, or a function/loop
/// exit. Closure bodies are not descended into (creating a closure
/// performs nothing); effects a clause actually performs are caught
/// separately by the checker's effect-frame delta.
#[allow(
  clippy::too_many_lines,
  reason = "one arm per expression kind in the purity walk"
)]
fn contract_impure_form(body: &Body, root: ExprId) -> bool {
  let mut stack = vec![root];
  let mut steps = 0_usize;
  while let Some(id) = stack.pop() {
    steps += 1;
    if steps > 10_000 {
      return true;
    }
    let Some(expr) = body.exprs.get(id.index()) else {
      continue;
    };
    match expr {
      Expr::Await(_)
      | Expr::Propagate(_)
      | Expr::Try(_)
      | Expr::Handle { .. }
      | Expr::Return(_)
      | Expr::Break
      | Expr::Continue => return true,
      Expr::Binary { left, right, .. }
      | Expr::Range {
        start: left,
        end: right,
        ..
      }
      | Expr::Index {
        object: left,
        index: right,
        ..
      }
      | Expr::Pipe { left, right } => {
        stack.push(*left);
        stack.push(*right);
      },
      Expr::Unary { arg, .. }
      | Expr::Spread(arg)
      | Expr::Unsafe(arg)
      | Expr::Member { object: arg, .. } => stack.push(*arg),
      Expr::Array(elems) | Expr::Tuple(elems) => stack.extend(elems.iter().copied()),
      Expr::Record { fields } => stack.extend(fields.iter().map(RecordField::value)),
      Expr::Template { exprs, .. } => stack.extend(exprs.iter().copied()),
      Expr::Call { callee, args, .. } => {
        stack.push(*callee);
        for arg in args {
          match arg {
            CallArg::Positional(arg) | CallArg::Spread(arg) | CallArg::Named { value: arg, .. } => {
              stack.push(*arg);
            },
          }
        }
      },
      Expr::New { callee, args } => {
        stack.push(*callee);
        stack.extend(args.iter().copied());
      },
      Expr::If {
        condition,
        then_branch,
        else_branch,
      } => {
        match condition {
          IfCondition::Expr(cond) => stack.push(*cond),
          IfCondition::Let { value, .. } => stack.push(*value),
        }
        stack.push(*then_branch);
        if let Some(else_branch) = else_branch {
          stack.push(*else_branch);
        }
      },
      Expr::Match { subject, arms } => {
        stack.push(*subject);
        for arm in arms {
          if let Some(guard) = arm.guard {
            stack.push(guard);
          }
          stack.push(arm.body);
        }
      },
      Expr::Block { statements, tail } => {
        for statement in statements {
          match statement {
            Statement::Let {
              init, else_block, ..
            } => {
              stack.push(*init);
              if let Some(else_block) = else_block {
                stack.push(*else_block);
              }
            },
            Statement::Expr(e) => stack.push(*e),
            Statement::Assign { target, value, .. } => {
              stack.push(*target);
              stack.push(*value);
              return true;
            },
            Statement::Return(_) => return true,
            Statement::LocalFn { definition, .. } => stack.push(*definition),
            Statement::For { iterable, body, .. } => {
              match iterable {
                ForIterable::Expr(e) => stack.push(*e),
                ForIterable::Range { start, end, .. } => {
                  stack.push(*start);
                  stack.push(*end);
                },
              }
              stack.push(*body);
            },
            Statement::While { condition, body } => {
              match condition {
                IfCondition::Expr(cond) => stack.push(*cond),
                IfCondition::Let { value, .. } => stack.push(*value),
              }
              stack.push(*body);
            },
            Statement::Break | Statement::Continue | Statement::Unsupported { .. } => {},
          }
        }
        if let Some(tail) = tail {
          stack.push(*tail);
        }
      },
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        if let togi_hir::JsxTag::Component(tag) = tag {
          stack.push(*tag);
        }
        stack.extend(attributes.iter().map(JsxAttribute::value));
        stack.extend(children.iter().copied());
      },
      Expr::Closure { .. }
      | Expr::Name(_)
      | Expr::Path(_)
      | Expr::StringLiteral(_)
      | Expr::NumberLiteral(_)
      | Expr::BooleanLiteral(_)
      | Expr::Unsupported { .. } => {},
    }
  }
  false
}

#[allow(
  clippy::too_many_lines,
  reason = "one arm per expression kind in the reference walk"
)]
fn walk_expr(
  body: &Body,
  id: ExprId,
  bound: &BTreeSet<String>,
  targets: &BTreeMap<String, usize>,
  edges: &mut BTreeSet<usize>,
  depth: usize,
) {
  if depth > MAX_DEPTH {
    return;
  }
  let Some(expr) = body.exprs.get(id.index()) else {
    return;
  };
  // Scoped forms (binders) live in their own walk to keep this dispatch
  // readable.
  if matches!(
    expr,
    Expr::Closure { .. }
      | Expr::Block { .. }
      | Expr::If { .. }
      | Expr::Match { .. }
      | Expr::Handle { .. }
  ) {
    walk_scoped_expr(body, expr, bound, targets, edges, depth);
    return;
  }
  match expr {
    Expr::Name(name) => note_reference(name, bound, targets, edges),
    Expr::Path(segments) =>
      if segments.len() == 2 {
        // A qualified method reference targets the method item.
        let qualified = format!("{}::{}", segments[0], segments[1]);
        if !note_reference_found(&qualified, bound, targets, edges)
          && let Some(first) = segments.first()
        {
          note_reference(first, bound, targets, edges);
        }
      } else if let Some(first) = segments.first() {
        note_reference(first, bound, targets, edges);
      },
    Expr::Member { object, .. } => walk_expr(body, *object, bound, targets, edges, depth + 1),
    Expr::Call { callee, args, .. } => {
      walk_expr(body, *callee, bound, targets, edges, depth + 1);
      for arg in args {
        match arg {
          CallArg::Positional(arg_id)
          | CallArg::Spread(arg_id)
          | CallArg::Named { value: arg_id, .. } => {
            walk_expr(body, *arg_id, bound, targets, edges, depth + 1);
          },
        }
      }
    },
    Expr::Record { fields } =>
      for field in fields {
        match field {
          RecordField::Field { value, .. } => {
            walk_expr(body, *value, bound, targets, edges, depth + 1);
          },
          RecordField::Spread(spread) => {
            walk_expr(body, *spread, bound, targets, edges, depth + 1);
          },
        }
      },
    Expr::Jsx {
      tag,
      attributes,
      children,
    } => {
      if let togi_hir::JsxTag::Component(tag_expr) = tag {
        walk_expr(body, *tag_expr, bound, targets, edges, depth + 1);
      }
      for attribute in attributes {
        walk_expr(body, attribute.value(), bound, targets, edges, depth + 1);
      }
      for child in children {
        walk_expr(body, *child, bound, targets, edges, depth + 1);
      }
    },
    Expr::Array(elems) | Expr::Tuple(elems) =>
      for elem in elems {
        walk_expr(body, *elem, bound, targets, edges, depth + 1);
      },
    Expr::Template { exprs, .. } =>
      for elem in exprs {
        walk_expr(body, *elem, bound, targets, edges, depth + 1);
      },
    Expr::Unary { arg, .. } => walk_expr(body, *arg, bound, targets, edges, depth + 1),
    Expr::Binary {
      left: a, right: b, ..
    }
    | Expr::Range {
      start: a, end: b, ..
    }
    | Expr::Index {
      object: a,
      index: b,
    }
    | Expr::Pipe { left: a, right: b } => {
      walk_expr(body, *a, bound, targets, edges, depth + 1);
      walk_expr(body, *b, bound, targets, edges, depth + 1);
    },
    Expr::New { callee, args } => {
      walk_expr(body, *callee, bound, targets, edges, depth + 1);
      for arg in args {
        walk_expr(body, *arg, bound, targets, edges, depth + 1);
      }
    },
    Expr::Propagate(inner)
    | Expr::Try(inner)
    | Expr::Await(inner)
    | Expr::Unsafe(inner)
    | Expr::Spread(inner) => walk_expr(body, *inner, bound, targets, edges, depth + 1),
    Expr::Return(value) =>
      if let Some(inner) = value {
        walk_expr(body, *inner, bound, targets, edges, depth + 1);
      },
    // Closure/Block/If/Match/Handle were handled by walk_scoped_expr above.
    Expr::Closure { .. }
    | Expr::Block { .. }
    | Expr::If { .. }
    | Expr::Match { .. }
    | Expr::Handle { .. }
    | Expr::StringLiteral(_)
    | Expr::NumberLiteral(_)
    | Expr::BooleanLiteral(_)
    | Expr::Break
    | Expr::Continue
    | Expr::Unsupported { .. } => {},
  }
}

/// The binder-introducing forms of the reference walk: closures,
/// blocks, `if` (let-condition binds in the then branch only) and
/// `match` arms (pattern names bind in guard and body).
fn walk_scoped_expr(
  body: &Body,
  expr: &Expr,
  bound: &BTreeSet<String>,
  targets: &BTreeMap<String, usize>,
  edges: &mut BTreeSet<usize>,
  depth: usize,
) {
  match expr {
    Expr::Closure {
      params,
      body: inner,
      ..
    } => {
      let mut inner_bound = bound.clone();
      for param in params {
        inner_bound.insert(param.name.clone());
      }
      walk_expr(body, *inner, &inner_bound, targets, edges, depth + 1);
    },
    Expr::Block { statements, tail } => {
      let mut inner_bound = bound.clone();
      walk_statements(
        body,
        statements,
        &mut inner_bound,
        targets,
        edges,
        depth + 1,
      );
      if let Some(tail) = tail {
        walk_expr(body, *tail, &inner_bound, targets, edges, depth + 1);
      }
    },
    Expr::If {
      condition,
      then_branch,
      else_branch,
    } => {
      let mut inner_bound = bound.clone();
      match condition {
        IfCondition::Expr(cond) => walk_expr(body, *cond, bound, targets, edges, depth + 1),
        IfCondition::Let { pattern, value } => {
          walk_expr(body, *value, bound, targets, edges, depth + 1);
          for name in pattern_names(body, *pattern) {
            inner_bound.insert(name);
          }
        },
      }
      walk_expr(body, *then_branch, &inner_bound, targets, edges, depth + 1);
      if let Some(else_id) = else_branch {
        walk_expr(body, *else_id, bound, targets, edges, depth + 1);
      }
    },
    Expr::Match { subject, arms } => {
      walk_expr(body, *subject, bound, targets, edges, depth + 1);
      for arm in arms {
        let mut inner_bound = bound.clone();
        for name in pattern_names(body, arm.pattern) {
          inner_bound.insert(name);
        }
        if let Some(guard) = arm.guard {
          walk_expr(body, guard, &inner_bound, targets, edges, depth + 1);
        }
        walk_expr(body, arm.body, &inner_bound, targets, edges, depth + 1);
      }
    },
    Expr::Handle { expr, clauses } => {
      walk_expr(body, *expr, bound, targets, edges, depth + 1);
      for clause in clauses {
        let (params, clause_body) = match clause {
          HandlerClause::Operation { params, body, .. }
          | HandlerClause::Return { params, body } => (params, *body),
        };
        let mut inner_bound = bound.clone();
        for param in params {
          inner_bound.insert(param.name.clone());
        }
        walk_expr(body, clause_body, &inner_bound, targets, edges, depth + 1);
      }
    },
    _ => {},
  }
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
    Some(Item::Effect(_)) => effect_decl(db, package, file, item).issues,
    _ => Vec::new(),
  };
  let text = file.text(db).to_owned();
  let mut diagnostics: Vec<Diagnostic> = issues
    .iter()
    .map(|issue| {
      let range = match issue.at {
        IssueAt::Param(index) => item_map
          .params
          .get(index as usize)
          .copied()
          .unwrap_or(item_map.range),
        IssueAt::Receiver => item_map
          .receiver
          .unwrap_or_else(|| item_map.name.unwrap_or(item_map.range)),
        _ => item_map.name.unwrap_or(item_map.range),
      };
      let mut diagnostic = Diagnostic::new(issue.code.clone(), issue.message.clone(), range);
      // Fixes (ticket 02): when the body determines the missing type
      // uniquely, offer to insert it. The inferred types come from
      // the body's own inference, so applying the fix always
      // type-checks against the body that produced it.
      if issue.code == MISSING_ANNOTATION_CODE
        && let IssueAt::Param(index) = issue.at
        && let Some(param_range) = item_map.params.get(index as usize).copied()
        && let Some(param_ty) = infer_body(db, package, file, item)
          .param_types
          .get(index as usize)
          .filter(|ty| !contains_unknown(ty))
      {
        diagnostic = diagnostic.with_fix(Fix {
          message: format!("add type annotation `: {param_ty}`"),
          edits: vec![TextEdit {
            range: TextRange::empty(param_range.end()),
            replacement: format!(": {param_ty}"),
          }],
        });
      }
      if issue.code == MISSING_RETURN_TYPE_CODE
        && let Some(return_ty) = infer_body(db, package, file, item)
          .return_type
          .filter(|ty| !contains_unknown(ty))
        && let Some(at) = return_type_insert_position(&text, item_map)
      {
        diagnostic = diagnostic.with_fix(Fix {
          message: format!("add return type `-> {return_ty}`"),
          edits: vec![TextEdit {
            range: TextRange::empty(at),
            replacement: format!(" -> {return_ty}"),
          }],
        });
      }
      diagnostic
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
#[allow(
  clippy::too_many_lines,
  reason = "the fix construction per diagnostic code"
)]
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
  // The fix for an ambiguous bare variant (ADR-0023) qualifies it as
  // the first candidate; the candidate sets live in resolution.
  let resolved = togi_hir::resolve_body(db, package, file, item);
  let expr_candidates: BTreeMap<ExprId, Vec<ConstructorTarget>> =
    resolved.expr_candidates.iter().cloned().collect();
  let pattern_candidates: BTreeMap<PatternId, Vec<ConstructorTarget>> =
    resolved.pattern_candidates.iter().cloned().collect();
  // The missing-effects fix needs the item's signature ranges (its
  // declared row, or where a row would be inserted).
  let tree_with = togi_hir::module_item_tree_with_source_map(db, file);
  let item_map = tree_with.source_map.items.get(item.index());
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
        IssueAt::ClosureParam { expr, index } if issue.code == MISSING_ANNOTATION_CODE => map
          .closure_param_ranges
          .get(expr.index())
          .and_then(|ranges| ranges.get(index as usize).copied())
          .unwrap_or_else(|| map.expr_ranges.get(expr.index()).copied().unwrap_or(empty)),
        IssueAt::ClosureParam { expr, .. } =>
          map.expr_ranges.get(expr.index()).copied().unwrap_or(empty),
        IssueAt::Item if issue.code == MISSING_EFFECTS_CODE => item_map
          .and_then(|item_map| item_map.name)
          .or_else(|| map.expr_ranges.first().copied())
          .unwrap_or(empty),
        IssueAt::Receiver | IssueAt::Item => map.expr_ranges.first().copied().unwrap_or(empty),
      };
      let mut diagnostic = if issue.warning {
        Diagnostic::warning(issue.code.clone(), issue.message.clone(), range)
      } else {
        Diagnostic::new(issue.code.clone(), issue.message.clone(), range)
      };
      if issue.code == MISSING_EFFECTS_CODE
        && let Some(item_map) = item_map
        && let Some(performed) = &types.effect_row
      {
        // The fix writes the full inferred row (union with any
        // declared row), sorted with the natives last.
        let declared = item_signature(db, package, file, item).effects;
        let merged = declared.as_ref().map_or_else(
          || performed.clone(),
          |declared| union_rows(declared, performed),
        );
        let row_text = merged.display();
        if !row_text.is_empty() {
          let fix = item_map.effects.map_or_else(
            || {
              item_map.signature_tail.map(|tail| Fix {
                message: format!("declare the row `with {row_text}`"),
                edits: vec![TextEdit {
                  range: TextRange::empty(tail.end()),
                  replacement: format!(" with {row_text}"),
                }],
              })
            },
            |row_range| {
              Some(Fix {
                message: format!("declare the row `with {row_text}`"),
                edits: vec![TextEdit {
                  range: row_range,
                  replacement: format!("with {row_text}"),
                }],
              })
            },
          );
          if let Some(fix) = fix {
            diagnostic = diagnostic.with_fix(fix);
          }
        }
      }
      if issue.code == MISSING_AWAIT_CODE {
        diagnostic = diagnostic.with_fix(Fix {
          message: "add `.await`".to_owned(),
          edits: vec![TextEdit {
            range: TextRange::empty(range.end()),
            replacement: ".await".to_owned(),
          }],
        });
      }
      if issue.code == NEEDLESS_AWAIT_CODE && u32::from(range.end()) >= 6 {
        diagnostic = diagnostic.with_fix(Fix {
          message: "remove the needless `.await`".to_owned(),
          edits: vec![TextEdit {
            range: TextRange::new(TextSize::from(u32::from(range.end()) - 6), range.end()),
            replacement: String::new(),
          }],
        });
      }
      if issue.code == AMBIGUOUS_VARIANT_CODE {
        let candidates = match issue.at {
          IssueAt::Expr(id) => expr_candidates.get(&id),
          IssueAt::Pattern(id) => pattern_candidates.get(&id),
          _ => None,
        };
        if let Some(first) = candidates.and_then(|candidates| candidates.first()) {
          let qualified = qualified_variant_name(first);
          diagnostic = diagnostic.with_fix(Fix {
            message: format!("qualify the variant as `{qualified}`"),
            edits: vec![TextEdit {
              range,
              replacement: qualified,
            }],
          });
        }
      }
      diagnostic
    })
    .collect();
  diagnostics.sort_by_key(|diagnostic| {
    diagnostic
      .range()
      .map_or(0, |range| u32::from(range.start()))
  });
  diagnostics
}

/// The byte position just after a function's parameter list — where a
/// `-> Type` fix inserts. With parameters, that is the `)` following
/// the last one; without, the `)` after the opening `(`.
fn return_type_insert_position(text: &str, item_map: &togi_hir::ItemSourceMap) -> Option<TextSize> {
  let bytes = text.as_bytes();
  let from = if let Some(last) = item_map.params.last() {
    u32::from(last.end()) as usize
  } else {
    let name_end = u32::from(item_map.name?.end()) as usize;
    let mut open = name_end;
    while open < bytes.len() && bytes[open] != b'(' {
      open += 1;
    }
    if open >= bytes.len() {
      return None;
    }
    open
  };
  let mut at = from;
  while at < bytes.len() && bytes[at] != b')' {
    at += 1;
  }
  if at >= bytes.len() {
    return None;
  }
  u32::try_from(at + 1).ok().map(TextSize::from)
}

/// The diagnostic code for an unsupported `#[derive(Encode)]` /
/// `#[derive(Decode)]` field shape (ADR-0009): the derived codec
/// would otherwise silently pass the value through unchecked.
pub const UNSUPPORTED_DERIVE_CODE: &str = "togi/unsupported-derive";

/// The `#[derive(...)]` flags of the declaration `decl`, if it is a
/// `struct`/`enum` in the package.
fn decl_derive_flags(
  db: &dyn Db,
  package: Package,
  decl: &DeclKey,
) -> Option<togi_hir::DeriveFlags> {
  let file = togi_db::package_file(db, package, decl.module.clone())?;
  let tree = togi_hir::module_item_tree(db, file);
  tree.items.iter().find_map(|item| match item {
    togi_hir::Item::Struct(item) if item.name == decl.name => Some(item.derives),
    togi_hir::Item::Enum(item) if item.name == decl.name => Some(item.derives),
    _ => None,
  })
}

/// Validates one field type for a derived `Encode`/`Decode` codec
/// (ADR-0009), appending a message per unsupported shape. `kind` is
/// `Encode` or `Decode`.
#[allow(
  clippy::too_many_arguments,
  reason = "the validation context threaded through the recursion"
)]
fn validate_codec_ty(
  db: &dyn Db,
  package: Package,
  ty: &Type,
  kind: &str,
  owner: &str,
  depth: usize,
  out: &mut Vec<String>,
) {
  if depth > 64 {
    return;
  }
  let unsupported = |what: &str, out: &mut Vec<String>| {
    out.push(format!(
      "`{owner}` derives `{kind}` but its field type includes {what}, which cannot be encoded/decoded soundly"
    ));
  };
  match ty.data() {
    TypeData::Never
    | TypeData::Unit
    | TypeData::Bool
    | TypeData::Number
    | TypeData::Int
    | TypeData::BigInt
    | TypeData::Str
    | TypeData::Literal(_) => {},
    TypeData::Extern => unsupported("`Extern`", out),
    TypeData::Unknown => unsupported("`Unknown`", out),
    TypeData::Var(_) | TypeData::Promise(_) => unsupported(&format!("`{ty}`"), out),
    TypeData::Param { name, .. } => {
      out.push(format!(
        "`{owner}` derives `{kind}` but its field type includes the uninstantiated generic parameter `{name}`, which cannot be encoded/decoded soundly"
      ));
    },
    TypeData::Function { .. } => unsupported("a function type", out),
    TypeData::Array(elem) | TypeData::Set(elem) => {
      validate_codec_ty(db, package, elem, kind, owner, depth + 1, out);
    },
    TypeData::Map(key, value) => {
      if !matches!(key.data(), TypeData::Str) {
        out.push(format!(
          "`{owner}` derives `{kind}` but its `Map` key type `{key}` is not `String`, so the map cannot be encoded/decoded as a JSON object"
        ));
      }
      validate_codec_ty(db, package, value, kind, owner, depth + 1, out);
    },
    TypeData::Tuple(elems) =>
      for elem in elems {
        validate_codec_ty(db, package, elem, kind, owner, depth + 1, out);
      },
    TypeData::Record { fields, .. } =>
      for (_, field_ty) in fields {
        validate_codec_ty(db, package, field_ty, kind, owner, depth + 1, out);
      },
    TypeData::Union(members) =>
      for member in members {
        validate_codec_ty(db, package, member, kind, owner, depth + 1, out);
      },
    TypeData::Nominal { decl, args, .. } => {
      if decl.module == "core" && (decl.name == "Option" || decl.name == "Result") {
        for arg in args {
          validate_codec_ty(db, package, arg, kind, owner, depth + 1, out);
        }
      } else if decl.module == "core" {
        unsupported(&format!("`{ty}`"), out);
      } else {
        let derives = decl_derive_flags(db, package, decl).unwrap_or_default();
        let ok = if kind == "Encode" {
          derives.encode
        } else {
          derives.decode
        };
        if !ok {
          out.push(format!(
            "`{owner}` derives `{kind}` but its field type `{ty}` does not derive `{kind}`"
          ));
        }
        for arg in args {
          validate_codec_ty(db, package, arg, kind, owner, depth + 1, out);
        }
      }
    },
  }
}

/// Diagnostics for `#[derive(Encode)]` / `#[derive(Decode)]`
/// declarations whose field shapes the derived codec cannot encode
/// or decode soundly (ADR-0009), instead of silently passing values
/// through unchecked.
fn derive_codec_diagnostics(
  db: &dyn Db,
  package: Package,
  file: SourceFile,
  tree: &togi_hir::ModuleItemTree,
) -> Vec<Diagnostic> {
  let with = togi_hir::module_item_tree_with_source_map(db, file);
  let mut diagnostics = Vec::new();
  for item in &tree.items {
    let (name, derives, field_tys): (String, togi_hir::DeriveFlags, Vec<Type>) = match item {
      togi_hir::Item::Struct(item) => {
        let fields = struct_fields(db, package, file, item.id);
        (
          item.name.clone(),
          item.derives,
          fields.fields.iter().map(|field| field.ty.clone()).collect(),
        )
      },
      togi_hir::Item::Enum(item) => {
        let variants = enum_variants(db, package, file, item.id);
        (
          item.name.clone(),
          item.derives,
          variants
            .variants
            .iter()
            .flat_map(|variant| {
              variant
                .fields
                .iter()
                .map(|field| field.ty.clone())
                .collect::<Vec<_>>()
            })
            .collect(),
        )
      },
      _ => continue,
    };
    if !derives.encode && !derives.decode {
      continue;
    }
    let range = with
      .source_map
      .items
      .get(item.id().index())
      .and_then(|item_map| item_map.name)
      .unwrap_or_else(|| TextRange::empty(TextSize::from(0)));
    for kind in ["Encode", "Decode"] {
      let active = if kind == "Encode" {
        derives.encode
      } else {
        derives.decode
      };
      if !active {
        continue;
      }
      let mut messages = Vec::new();
      for ty in &field_tys {
        validate_codec_ty(db, package, ty, kind, &name, 0, &mut messages);
      }
      messages.sort();
      messages.dedup();
      for message in messages {
        diagnostics.push(Diagnostic::new(UNSUPPORTED_DERIVE_CODE, message, range));
      }
    }
  }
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
  diagnostics.extend(derive_codec_diagnostics(db, package, file, &tree));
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
  // The built-in `decode::<T>(…)` is bound by inference, not by name
  // resolution, so resolution's `unknown name decode` stands next to
  // the (valid) call: drop that one diagnostic where a recorded
  // decode call's callee range covers it.
  let mut decode_ranges: Vec<TextRange> = Vec::new();
  // Likewise `resume` in a `ctl` clause body (ADR-0016): bound by
  // inference, not by name resolution, so resolution's `unknown name
  // resume` stands next to the valid call; drop it where a recorded
  // `ctl` clause body's range covers it.
  let mut resume_ranges: Vec<TextRange> = Vec::new();
  let tree = togi_hir::module_item_tree(db, file);
  for item in &tree.items {
    let item_id = match item {
      Item::Function(item) => item.id,
      Item::TopLevel(item) => item.id,
      Item::ExportDefault(item) => item.id,
      _ => continue,
    };
    let types = infer_body(db, package, file, item_id);
    if types.decode_calls.is_empty() && types.ctl_handle_effects.is_empty() {
      continue;
    }
    let with = togi_hir::function_body_with_source_map(db, file, item_id);
    for (call_id, _) in &types.decode_calls {
      let Some(Expr::Call { callee, .. }) = with.body.exprs.get(call_id.index()) else {
        continue;
      };
      if let Some(range) = with.source_map.expr_ranges.get(callee.index()) {
        decode_ranges.push(*range);
      }
    }
    for (handle_id, ctl_pairs) in &types.ctl_handle_effects {
      let Some(Expr::Handle { clauses, .. }) = with.body.exprs.get(handle_id.index()) else {
        continue;
      };
      for clause in clauses {
        let HandlerClause::Operation {
          name,
          body: clause_body,
          ..
        } = clause
        else {
          continue;
        };
        if ctl_pairs.iter().any(|(_, op)| op == name)
          && let Some(range) = with.source_map.expr_ranges.get(clause_body.index())
        {
          resume_ranges.push(*range);
        }
      }
    }
  }
  if !decode_ranges.is_empty() {
    diagnostics.retain(|diagnostic| {
      !(diagnostic.code() == UNRESOLVED_NAME_CODE
        && diagnostic.message().contains("`decode`")
        && diagnostic.range().is_some_and(|range| {
          decode_ranges
            .iter()
            .any(|decode| (decode.start() .. decode.end()).contains(&range.start()))
        }))
    });
  }
  if !resume_ranges.is_empty() {
    diagnostics.retain(|diagnostic| {
      !(diagnostic.code() == UNRESOLVED_NAME_CODE
        && diagnostic.message().contains("`resume`")
        && diagnostic.range().is_some_and(|range| {
          resume_ranges
            .iter()
            .any(|clause| (clause.start() .. clause.end()).contains(&range.start()))
        }))
    });
  }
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
      Item::Effect(effect_item) => {
        let decl = effect_decl(db, package, file, effect_item.id);
        let generics = dump_generics(&decl.generic_params);
        let _ = writeln!(out, "effect {}{generics} {{", effect_item.name);
        for operation in &decl.operations {
          let kind = if operation.ctl { "ctl" } else { "fn" };
          let params: Vec<String> = operation.params.iter().map(ToString::to_string).collect();
          let _ = writeln!(
            out,
            "  {kind} {}({}) -> {}",
            operation.name,
            params.join(", "),
            operation.ret
          );
        }
        out.push_str("}\n");
      },
      Item::EffectAlias(alias_item) => {
        let generics = dump_generics(&alias_item.generic_params);
        let text = alias_item
          .effects
          .iter()
          .map(|term| term.name.clone())
          .collect::<Vec<_>>()
          .join(" + ");
        let _ = writeln!(out, "effect {}{generics} = {text}", alias_item.name);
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
      let display = param.pattern_text.as_deref().unwrap_or(&param.name);
      param
        .ty
        .as_ref()
        .map_or_else(|| display.to_owned(), |ty| format!("{display}: {ty}"))
    })
    .collect();
  let display = sig.receiver_type_name.as_ref().map_or_else(
    || fn_item.name.clone(),
    |type_name| format!("{type_name}::{}", fn_item.name),
  );
  let row = sig.effects.or(inferred.effect_row).unwrap_or_default();
  let row_text = if row.is_empty() {
    String::new()
  } else {
    format!(" with {}", row.display())
  };
  let _ = writeln!(
    out,
    "fn {display}{generics}({}) -> {ret}{row_text}",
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

/// The closest method name to `name` by edit distance, under the
/// same tight threshold as name resolution's suggestions (ties break
/// towards the lexicographically smallest candidate).
fn method_suggestion(name: &str, candidates: &[String]) -> Option<String> {
  let name = name.trim();
  let length = name.chars().count();
  if length <= 1 {
    return None;
  }
  let threshold = if length <= 4 { 1 } else { 2 };
  let mut best: Option<(usize, &str)> = None;
  for candidate in candidates {
    let candidate = candidate.as_str();
    let distance = edit_distance(name, candidate);
    if distance > threshold {
      continue;
    }
    match best {
      Some((best_distance, _)) if distance >= best_distance => {},
      _ => best = Some((distance, candidate)),
    }
  }
  best.map(|(_, candidate)| candidate.to_owned())
}

/// Levenshtein distance over chars (mirrors resolution's helper).
fn edit_distance(left: &str, right: &str) -> usize {
  let left: Vec<char> = left.chars().collect();
  let right: Vec<char> = right.chars().collect();
  if left.is_empty() {
    return right.len();
  }
  if right.is_empty() {
    return left.len();
  }
  let mut previous: Vec<usize> = (0 ..= right.len()).collect();
  let mut current: Vec<usize> = vec![0; right.len() + 1];
  for (i, left_char) in left.iter().enumerate() {
    current[0] = i + 1;
    for (j, right_char) in right.iter().enumerate() {
      let cost = usize::from(left_char != right_char);
      current[j + 1] = (previous[j + 1] + 1)
        .min(current[j] + 1)
        .min(previous[j] + cost);
    }
    std::mem::swap(&mut previous, &mut current);
  }
  previous[right.len()]
}

/// How a constructor is named qualified (`Shape::Rect`, `Option::Some`):
/// the spelling an ambiguous-variant fix writes.
fn qualified_variant_name(target: &ConstructorTarget) -> String {
  if target.enum_name.is_empty() {
    match target.kind {
      ConstructorKind::Some | ConstructorKind::None => format!("Option::{}", target.name),
      _ => format!("Result::{}", target.name),
    }
  } else {
    format!("{}::{}", target.enum_name, target.name)
  }
}

/// The runtime key of a constructor-pattern field at `index` for
/// `target` (mirrors resolution's `field_runtime_key`): `None` when
/// the field is the subject itself (a newtype struct, `Some(x)`),
/// `value` for an unnamed single variant field, else the declared
/// name (or `fallback` when no declared field matched).
fn pattern_field_runtime_key(
  target: &ConstructorTarget,
  index: Option<usize>,
  fallback: &str,
) -> Option<String> {
  if target.kind == ConstructorKind::Some {
    return None;
  }
  let single_unnamed_variant = target.kind == ConstructorKind::Variant
    && target.fields.len() == 1
    && target.fields[0].is_none();
  match index {
    Some(index) => {
      if target.kind == ConstructorKind::Struct
        && target.fields.len() == 1
        && target.fields[0].is_none()
      {
        return None;
      }
      if single_unnamed_variant {
        return Some("value".to_owned());
      }
      Some(
        target
          .fields
          .get(index)
          .cloned()
          .flatten()
          .unwrap_or_else(|| index.to_string()),
      )
    },
    None => Some(if fallback.is_empty() {
      if single_unnamed_variant {
        "value".to_owned()
      } else {
        "0".to_owned()
      }
    } else {
      fallback.to_owned()
    }),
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

/// The callee and parameter names a call's argument mismatches are
/// labelled with (`expected String, found Int (parameter `name` of
/// `greet`)`), when the callee's signature is known.
struct ArgContext {
  callee: String,
  params: Vec<String>,
}

impl ArgContext {
  /// The context for a signature's parameters as its arguments
  /// receive them (`self` skipped for a method signature).
  fn from_signature(sig: &crate::signatures::FnSignature, callee: String) -> Self {
    let skip = usize::from(sig.has_self);
    Self {
      callee,
      params: sig
        .params
        .iter()
        .skip(skip)
        .map(|param| param.name.clone())
        .collect(),
    }
  }
}

/// One deferred `?`-against-return check: `err` is the operand
/// `Result`'s error type (`None` for an `Option` operand), and
/// `ret` is the enclosing function's return type as captured while
/// its body was being checked (a variable that later binds).
struct PropagateCheck {
  expr: ExprId,
  kind: PropagateKind,
  err: Option<Type>,
  ret: Type,
}

/// The native `Async` effect application.
fn native_async_app() -> EffectApp {
  EffectApp {
    decl: DeclKey::core("Async"),
    name: "Async".to_owned(),
    args: Vec::new(),
  }
}

/// The native `Js` effect application.
fn native_js_app() -> EffectApp {
  EffectApp {
    decl: DeclKey::core("Js"),
    name: "Js".to_owned(),
    args: Vec::new(),
  }
}

/// Whether every concrete effect and declared effect parameter of
/// `performed` is named by `declared` (declaration-level: a generic
/// `State<S>` row covers any instantiation). Used for the declared-row
/// checks, where a larger declared row is allowed.
fn row_subset_decl(performed: &EffectRow, declared: &EffectRow) -> bool {
  performed
    .effects
    .iter()
    .all(|app| declared.contains_decl(&app.decl))
    && performed.vars.iter().all(|var| {
      match var {
      EffectVar::Var(_) => true,
      EffectVar::Param { owner, index, .. } => declared.vars.iter().any(|declared_var| {
        matches!(declared_var, EffectVar::Param{owner: o, index: i, ..} if o == owner && i == index)
      }),
    }
    })
}

/// Whether `ty` mentions `Extern` or `Unknown` anywhere outside a
/// function type (the interim JavaScript holes: such values may be
/// promises at runtime — `new Promise(…)` infers `Unknown` today —
/// so `.await` on them is not needless).
fn type_mentions_extern(ty: &Type) -> bool {
  fn go(ty: &Type, depth: usize) -> bool {
    if depth > 32 {
      return false;
    }
    match ty.data() {
      TypeData::Extern | TypeData::Unknown => true,
      TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) => go(elem, depth + 1),
      TypeData::Map(key, value) => go(key, depth + 1) || go(value, depth + 1),
      TypeData::Tuple(elems) | TypeData::Union(elems) =>
        elems.iter().any(|elem| go(elem, depth + 1)),
      TypeData::Record { fields, .. } => fields.iter().any(|(_, ty)| go(ty, depth + 1)),
      TypeData::Nominal { args, .. } => args.iter().any(|arg| go(arg, depth + 1)),
      _ => false,
    }
  }
  go(ty, 0)
}

/// Bare JavaScript-global calls known pure (no `Js`, ADR-0016's list).
const PURE_BARE_GLOBALS: &[&str] = &[
  "decodeURI",
  "decodeURIComponent",
  "encodeURI",
  "encodeURIComponent",
  "isFinite",
  "isNaN",
  "parseFloat",
  "parseInt",
];

/// Whether the call path `segments` (a callee's flattened path) is on
/// the pure built-in list: `Math.*`, `JSON.stringify`/`parse`,
/// `Number.isNaN` and friends, and the pure bare globals. Everything
/// else on an `Extern` value performs `Js`.
fn is_pure_extern_callee(segments: &[String]) -> bool {
  match segments {
    [name] => PURE_BARE_GLOBALS.contains(&name.as_str()),
    [first, member, ..] =>
      (first == "Math")
        || (first == "JSON" && matches!(member.as_str(), "stringify" | "parse"))
        || (first == "Number"
          && matches!(
            member.as_str(),
            "isNaN" | "isFinite" | "isInteger" | "parseInt" | "parseFloat"
          ))
        || (first == "String" && matches!(member.as_str(), "fromCharCode" | "fromCodePoint")),
    _ => false,
  }
}

/// One resolved `handle` operation clause: the effect and operation
/// it names, with the clause's written parameters and body.
struct ResolvedClause {
  decl: crate::signatures::EffectDecl,
  operation: crate::signatures::OperationSig,
  params: Vec<togi_hir::Param>,
  body: ExprId,
}

/// The effects performed so far in one function frame (the item body
/// or one closure body). A `handle` pushes the handled declarations
/// onto `handled` while its expression is checked, so performing
/// them there does not join this frame's row; clause bodies are
/// checked after the pop, so their effects do join it.
#[derive(Debug, Clone, Default)]
struct EffectFrame {
  /// Concrete effects performed, in first-performed order.
  effects: Vec<EffectApp>,
  /// Row variables performed (unbound inference variables and rigid
  /// effect parameters of the enclosing declaration).
  vars: Vec<EffectVar>,
  /// Stack of handled-effect declaration sets (nested `handle`s).
  handled: Vec<BTreeSet<DeclKey>>,
  /// First expression performing each declaration (for the
  /// top-level unhandled-effect diagnostic).
  performed_at: BTreeMap<DeclKey, ExprId>,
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
  /// Bare-variant candidate sets from resolution (ADR-0023), for the
  /// names several enums in scope provide.
  expr_candidates: BTreeMap<ExprId, Vec<ConstructorTarget>>,
  pattern_candidates: BTreeMap<PatternId, Vec<ConstructorTarget>>,
  /// The candidate inference chose, per expression/pattern.
  expr_choices: BTreeMap<ExprId, ConstructorTarget>,
  pattern_choices: BTreeMap<PatternId, VariantPatternInfo>,
  /// Matches proven exhaustive over a concrete type.
  exhaustive_matches: BTreeSet<ExprId>,
  /// How each `?` was typed (see [`BodyTypes::propagates`]).
  propagates: BTreeMap<ExprId, PropagateKind>,
  /// `?` checks deferred until the enclosing function's return
  /// type is known (an inferred return is a variable while the
  /// body is checked, and only later settles to `Option`/`Result`).
  propagate_checks: Vec<PropagateCheck>,
  /// Intrinsic method calls settled by inference.
  intrinsic_calls: BTreeMap<ExprId, IntrinsicCall>,
  /// Payload types of `Some(…)` constructions, by expression.
  some_payloads: BTreeMap<ExprId, Type>,
  /// Concrete types pinned by `decode::<T>(…)` calls, by expression.
  decode_calls: BTreeMap<ExprId, Type>,
  /// Method calls settled by inference, by call expression.
  method_calls: BTreeMap<ExprId, MethodCall>,
  /// Method values settled by inference, by expression.
  method_values: BTreeMap<ExprId, MethodValue>,
  /// Usefulness states on the current recursion path (see
  /// [`Checker::useful`]).
  useful_active: std::collections::HashSet<UsefulState>,
  subs: BTreeMap<u32, Type>,
  next_var: u32,
  /// Row-variable substitutions (effect rows bound to row variables).
  row_subs: BTreeMap<u32, EffectRow>,
  next_row_var: u32,
  /// Effect-parameter → fresh row variable cache for the
  /// instantiation in progress (cleared at each entry point so one
  /// parameter maps to one variable within an instantiation).
  instantiate_row_vars: BTreeMap<(String, u32), u32>,
  /// Per-function performed-effect frames (item body, then closures).
  effect_frames: Vec<EffectFrame>,
  /// Calls whose row definitely includes `Async` and were not yet
  /// `.await`ed (drained as missing-await issues at the body end).
  pending_async: BTreeSet<ExprId>,
  /// The (instantiated) row of each call expression, for the
  /// `.await` rule.
  call_rows: BTreeMap<ExprId, EffectRow>,
  /// Expressions codegen cannot emit yet (see
  /// [`BodyTypes::effect_uses`]).
  effect_uses: Vec<(ExprId, String)>,
  /// Resolved operation-clause effects per `handle` (see
  /// [`BodyTypes::handle_effects`]).
  handle_effects: BTreeMap<ExprId, Vec<(String, String)>>,
  /// Resolved `ctl` operation clauses per `handle` (see
  /// [`BodyTypes::ctl_handle_effects`]).
  ctl_handle_effects: BTreeMap<ExprId, Vec<(String, String)>>,
  /// Extra effects from the last failed function-row assignability,
  /// consumed by [`Checker::mismatch`] to name `togi/effect-mismatch`.
  effect_mismatch_extra: Option<Vec<String>>,
  /// While computing a recursive SCC's shared rows directly, the
  /// current per-item rows intra-group calls are checked against.
  scc_overrides: Option<BTreeMap<ItemId, EffectRow>>,
  scopes: Vec<BTreeMap<String, Type>>,
  issues: Vec<TypeIssue>,
  expr_types: BTreeMap<ExprId, Type>,
  pattern_types: BTreeMap<PatternId, Type>,
  /// Patterns written as parameters (destructured by a synthetic
  /// `let` at the top of the body): exhaustiveness-checked for
  /// refutability (`togi/refutable-parameter`).
  param_patterns: BTreeSet<PatternId>,
  bindings: Vec<(String, Type, PatternId)>,
  /// Stack of enclosing-function return expectations (annotations or a
  /// fresh variable for an inferred return).
  return_stack: Vec<Type>,
  depth: usize,
  /// Types for top-level `let`s referenced from this body (annotation
  /// when written, else one cached variable per name).
  module_lets: BTreeMap<String, Type>,
  /// Lazily fetched call-graph components of this module, keyed by item
  /// index: `(component id, cyclic)`.
  sccs: Option<BTreeMap<u32, (u32, bool)>>,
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
      expr_candidates: resolved.expr_candidates.into_iter().collect(),
      pattern_candidates: resolved.pattern_candidates.into_iter().collect(),
      expr_choices: BTreeMap::new(),
      pattern_choices: BTreeMap::new(),
      exhaustive_matches: BTreeSet::new(),
      propagates: BTreeMap::new(),
      propagate_checks: Vec::new(),
      intrinsic_calls: BTreeMap::new(),
      some_payloads: BTreeMap::new(),
      decode_calls: BTreeMap::new(),
      method_calls: BTreeMap::new(),
      method_values: BTreeMap::new(),
      useful_active: std::collections::HashSet::new(),
      subs: BTreeMap::new(),
      next_var: 0,
      row_subs: BTreeMap::new(),
      next_row_var: 0,
      instantiate_row_vars: BTreeMap::new(),
      effect_frames: Vec::new(),
      pending_async: BTreeSet::new(),
      call_rows: BTreeMap::new(),
      effect_uses: Vec::new(),
      handle_effects: BTreeMap::new(),
      ctl_handle_effects: BTreeMap::new(),
      effect_mismatch_extra: None,
      scc_overrides: None,
      scopes: vec![BTreeMap::new()],
      issues: Vec::new(),
      expr_types: BTreeMap::new(),
      pattern_types: BTreeMap::new(),
      param_patterns: body
        .params
        .iter()
        .filter_map(|param| param.pattern)
        .collect(),
      bindings: Vec::new(),
      return_stack: Vec::new(),
      depth: 0,
      module_lets: BTreeMap::new(),
      sccs: None,
    }
  }

  /// Seeds the outermost scope with the function's parameters (their
  /// signature types; a missing annotation is a fresh variable so the
  /// body can still be checked) and reports `togi/recursive-inference`
  /// for a private function in a recursive call-graph cycle, whose
  /// return type cannot be inferred (ADR-0003). Exported functions
  /// already get `togi/missing-return-type` from their signature, so
  /// they are exempt. Returns the parameter variables in declaration
  /// order (their pruned types feed the `togi/missing-annotation` fix).
  fn seed_function_params(&mut self) -> Vec<Type> {
    let mut param_vars: Vec<Type> = Vec::new();
    for param in self.signature.params.clone() {
      let ty = param.ty.unwrap_or_else(|| self.fresh());
      if let Some(scope) = self.scopes.first_mut() {
        scope.insert(param.name, ty.clone());
      }
      param_vars.push(ty);
    }
    if self.signature.return_type.is_none()
      && !self.signature.exported
      && self.in_same_cyclic_scc(self.item_id)
    {
      let name = self.signature.name.clone();
      self.issues.push(TypeIssue::new(
        RECURSIVE_INFERENCE_CODE,
        format!("function `{name}` is recursive and needs a return type"),
        IssueAt::Item,
      ));
    }
    param_vars
  }

  #[allow(
    clippy::too_many_lines,
    reason = "the whole-body driver: seed, statements, tail, prune"
  )]
  fn run(&mut self) -> BodyTypes {
    self.effect_frames.push(EffectFrame::default());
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
    let param_vars = if is_function {
      self.seed_function_params()
    } else {
      Vec::new()
    };
    if is_function {
      self.check_contracts();
      self.check_refinements();
    }
    self.hoist_local_fns(&self.body.statements.clone());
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
    // Deferred `?` checks run now that inferred return variables
    // have settled, and before anything is pruned for the result.
    self.check_propagates();
    // Effects: every definitely-async call not awaited is reported,
    // and the performed row is settled against the declaration rule
    // (exported functions must declare their row; top-level code may
    // perform only the natives).
    let performed_at: BTreeMap<DeclKey, ExprId> = self
      .effect_frames
      .first()
      .map_or_else(BTreeMap::new, |frame| frame.performed_at.clone());
    let performed_raw = self
      .effect_frames
      .first()
      .map_or_else(EffectRow::empty, |frame| EffectRow {
        effects: frame.effects.clone(),
        vars: frame.vars.clone(),
      });
    let performed = self.prune_row(&performed_raw);
    for id in std::mem::take(&mut self.pending_async) {
      self.issues.push(TypeIssue::new(
        MISSING_AWAIT_CODE,
        "this call definitely performs `Async`, so it must be followed by `.await`".to_owned(),
        IssueAt::Expr(id),
      ));
    }
    let is_top_level = matches!(
      self.tree.items.get(self.item_id.index()),
      Some(Item::TopLevel(_) | Item::ExportDefault(_))
    );
    if is_top_level {
      for app in &performed.effects {
        if app.is_native() {
          continue;
        }
        let at = performed_at
          .get(&app.decl)
          .map_or(IssueAt::Item, |id| IssueAt::Expr(*id));
        self.issues.push(TypeIssue::new(
          UNHANDLED_EFFECT_CODE,
          format!(
            "top-level code performs `{}`; handle it with `handle` or move it into a function",
            app.display()
          ),
          at,
        ));
      }
    }
    if is_function && !performed.is_empty() {
      self.check_declared_row(&performed);
    }
    if is_function {
      if let Some(ret) = &return_type {
        let pruned = self.prune(ret);
        return_type = Some(pruned);
      }
    } else {
      return_type = None;
    }
    let expr_types: Vec<(ExprId, Type)> = self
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
    let param_types: Vec<Type> = param_vars.iter().map(|ty| self.prune(ty)).collect();
    // Effect-name clashes (ADR-0007): two different effects sharing
    // one name make a row unusable as a handlers object. Reported
    // once per clashing name per body, at the first place the row
    // appears (performed site, declared row, then expression and
    // parameter types in order).
    {
      let mut candidates: Vec<(String, DeclKey, DeclKey, IssueAt)> = Vec::new();
      let mut consider = |row: &EffectRow, at: IssueAt| -> () {
        if let Some((name, first, second)) = effect_name_clash(row)
          && !candidates.iter().any(|(seen, _, _, _)| seen == &name)
        {
          candidates.push((name, first, second, at));
        }
      };
      if let Some((_, _, second)) = effect_name_clash(&performed) {
        let at = performed_at
          .get(&second)
          .map_or(IssueAt::Item, |id| IssueAt::Expr(*id));
        consider(&performed, at);
      }
      if let Some(declared) = &self.signature.effects {
        consider(declared, IssueAt::Item);
      }
      for (id, ty) in &expr_types {
        let mut rows = Vec::new();
        collect_function_rows(ty, &mut rows);
        for row in &rows {
          consider(row, IssueAt::Expr(*id));
        }
      }
      for (index, ty) in param_types.iter().enumerate() {
        let mut rows = Vec::new();
        collect_function_rows(ty, &mut rows);
        for row in &rows {
          consider(
            row,
            IssueAt::Param(u16::try_from(index).unwrap_or(u16::MAX)),
          );
        }
      }
      for (name, first, second, at) in candidates {
        self.issues.push(TypeIssue::new(
          EFFECT_NAME_CLASH_CODE,
          format!(
            "two different effects are both named `{name}` (`{}`, `{}`) in one row; handlers are keyed by effect name",
            first.module, second.module
          ),
          at,
        ));
      }
    }
    BodyTypes {
      expr_types,
      pattern_types,
      bindings,
      return_type,
      param_types,
      issues: std::mem::take(&mut self.issues),
      expr_ctors: self
        .expr_choices
        .iter()
        .map(|(id, t)| (*id, t.clone()))
        .collect(),
      pattern_ctors: self
        .pattern_choices
        .iter()
        .map(|(id, info)| (*id, info.clone()))
        .collect(),
      exhaustive_matches: self.exhaustive_matches.iter().copied().collect(),
      propagates: self
        .propagates
        .iter()
        .map(|(id, kind)| (*id, *kind))
        .collect(),
      intrinsic_calls: self
        .intrinsic_calls
        .iter()
        .map(|(id, call)| (*id, call.clone()))
        .collect(),
      some_payloads: self
        .some_payloads
        .iter()
        .map(|(id, ty)| (*id, self.prune(ty)))
        .collect(),
      decode_calls: self
        .decode_calls
        .iter()
        .map(|(id, ty)| (*id, self.prune(ty)))
        .collect(),
      method_calls: self
        .method_calls
        .iter()
        .map(|(id, call)| (*id, call.clone()))
        .collect(),
      method_values: self
        .method_values
        .iter()
        .map(|(id, value)| (*id, value.clone()))
        .collect(),
      effect_row: Some(performed),
      effect_uses: std::mem::take(&mut self.effect_uses),
      handle_effects: std::mem::take(&mut self.handle_effects)
        .into_iter()
        .collect(),
      ctl_handle_effects: std::mem::take(&mut self.ctl_handle_effects)
        .into_iter()
        .collect(),
    }
  }

  /// Checks `#[requires(...)]` / `#[ensures(...)]` clauses (ADR-0029):
  /// each must be a pure `Bool` expression in the parameter scope, with
  /// `result` (the return type) additionally bound for `ensures`. The
  /// effect frame, pending-async set and deferred `?` checks are
  /// snapshotted and restored around each clause, so a contract's
  /// effects (reported as `togi/contract-effect`) never join the
  /// function's own row; type mismatches inside the clause still
  /// surface as ordinary issues at their expressions.
  fn check_contracts(&mut self) {
    if self.body.requires.is_empty() && self.body.ensures.is_empty() {
      return;
    }
    let bool_ty = Type::bool_();
    let clauses: Vec<(&str, Vec<togi_hir::ContractClause>)> = vec![
      ("requires", self.body.requires.clone()),
      ("ensures", self.body.ensures.clone()),
    ];
    for (kind, clauses) in clauses {
      for clause in clauses {
        let frame_before = self.effect_frames.clone();
        let pending_before = self.pending_async.clone();
        let propagates_before = self.propagate_checks.len();
        let effect_uses_before = self.effect_uses.len();
        let impure_form = contract_impure_form(&self.body, clause.expr);
        if kind == "ensures" {
          let result_ty = self
            .return_stack
            .last()
            .cloned()
            .unwrap_or_else(Type::unknown);
          self
            .scopes
            .push(BTreeMap::from([("result".to_owned(), result_ty)]));
          let _ = self.infer(clause.expr, Some(&bool_ty));
          self.scopes.pop();
        } else {
          let _ = self.infer(clause.expr, Some(&bool_ty));
        }
        let frame_after = self.effect_frames.first().cloned().unwrap_or_default();
        let frame_before_head = frame_before.first().cloned().unwrap_or_default();
        let performed_effects = frame_after.effects.len() > frame_before_head.effects.len()
          || frame_after.vars.len() > frame_before_head.vars.len();
        let impure = impure_form
          || performed_effects
          || self.propagate_checks.len() > propagates_before
          || self.effect_uses.len() > effect_uses_before;
        self.effect_frames = frame_before;
        self.pending_async = pending_before;
        self.propagate_checks.truncate(propagates_before);
        if impure {
          let label = clause.name.as_ref().map_or_else(
            || format!("`#[{kind}]` contract"),
            |name| format!("`#[{kind}({name}: …)]` contract"),
          );
          self.issues.push(TypeIssue::new(
            "togi/contract-effect",
            format!("{label} must be pure: specifications may not perform effects"),
            IssueAt::Expr(clause.expr),
          ));
        }
      }
    }
  }

  /// Checks refinement predicates (ADR-0029): each `T where expr` on a
  /// parameter or the return type must be a pure `Bool` expression with
  /// `self` bound to the base type `T` (the signature type, which a
  /// refined annotation lowers to). Effects are snapshotted and
  /// restored around each predicate, exactly as for contracts.
  fn check_refinements(&mut self) {
    if self.body.refinements.is_empty() {
      return;
    }
    let bool_ty = Type::bool_();
    for guard in self.body.refinements.clone() {
      let frame_before = self.effect_frames.clone();
      let pending_before = self.pending_async.clone();
      let propagates_before = self.propagate_checks.len();
      let effect_uses_before = self.effect_uses.len();
      let impure_form = contract_impure_form(&self.body, guard.expr);
      let self_ty = match guard.target {
        togi_hir::RefinementTarget::Param(index) => self
          .signature
          .params
          .get(index)
          .and_then(|param| param.ty.clone())
          .unwrap_or_else(Type::unknown),
        togi_hir::RefinementTarget::Return => self
          .return_stack
          .last()
          .cloned()
          .or_else(|| self.signature.return_type.clone())
          .unwrap_or_else(Type::unknown),
      };
      self
        .scopes
        .push(BTreeMap::from([("self".to_owned(), self_ty)]));
      let ty = self.infer(guard.expr, Some(&bool_ty));
      self.scopes.pop();
      let frame_after = self.effect_frames.first().cloned().unwrap_or_default();
      let frame_before_head = frame_before.first().cloned().unwrap_or_default();
      let performed_effects = frame_after.effects.len() > frame_before_head.effects.len()
        || frame_after.vars.len() > frame_before_head.vars.len();
      let impure = impure_form
        || performed_effects
        || self.propagate_checks.len() > propagates_before
        || self.effect_uses.len() > effect_uses_before;
      self.effect_frames = frame_before;
      self.pending_async = pending_before;
      self.propagate_checks.truncate(propagates_before);
      if impure {
        self.issues.push(TypeIssue::new(
          "togi/invalid-refinement",
          "refinement predicate must be pure: specifications may not perform effects",
          IssueAt::Expr(guard.expr),
        ));
      } else if !matches!(
        ty.data(),
        TypeData::Bool | TypeData::Unknown | TypeData::Extern | TypeData::Never | TypeData::Var(_)
      ) {
        self.issues.push(TypeIssue::new(
          "togi/invalid-refinement",
          format!("refinement predicate must be Bool, found {ty}"),
          IssueAt::Expr(guard.expr),
        ));
      }
    }
  }

  /// The export/declaration rule for one function's performed row
  /// (ADR-0007): an exported function must declare a non-empty row;
  /// any declared row must cover what the body performs. The fix is
  /// added by the rangeful diagnostics from the stored row.
  fn check_declared_row(&mut self, performed: &EffectRow) {
    let name = self.signature.name.clone();
    match &self.signature.effects {
      None =>
        if self.signature.exported {
          self.issues.push(TypeIssue::new(
            MISSING_EFFECTS_CODE,
            format!(
              "exported function `{name}` performs effects {} but does not declare them (write `with {}`)",
              performed.display(),
              performed.display()
            ),
            IssueAt::Item,
          ));
        },
      Some(declared) =>
        if !row_subset_decl(performed, declared) {
          let merged = union_rows(declared, performed);
          self.issues.push(TypeIssue::new(
            MISSING_EFFECTS_CODE,
            format!(
              "function `{name}` performs effects {} that its row does not declare (write `with {}`)",
              performed.display(),
              merged.display()
            ),
            IssueAt::Item,
          ));
        },
    }
  }

  fn fresh(&mut self) -> Type {
    let id = self.next_var;
    self.next_var += 1;
    Type::var(id)
  }

  /// A fresh effect-row inference variable.
  const fn fresh_row_var(&mut self) -> u32 {
    let id = self.next_row_var;
    self.next_row_var += 1;
    id
  }

  /// Resolves bound row variables in `row` (recursively, duplicates
  /// collapsed); unbound variables and rigid parameters remain.
  fn resolve_row(&self, row: &EffectRow) -> EffectRow {
    self.resolve_row_seen(row, &mut BTreeSet::new())
  }

  fn resolve_row_seen(&self, row: &EffectRow, seen: &mut BTreeSet<u32>) -> EffectRow {
    let mut out = EffectRow::empty();
    for app in &row.effects {
      if !out.effects.contains(app) {
        out.effects.push(app.clone());
      }
    }
    for var in &row.vars {
      match var {
        EffectVar::Param { .. } =>
          if !out.vars.contains(var) {
            out.vars.push(var.clone());
          },
        EffectVar::Var(id) => {
          if !seen.insert(*id) {
            continue;
          }
          if let Some(bound) = self.row_subs.get(id).cloned() {
            let merged = self.resolve_row_seen(&bound, seen);
            for app in merged.effects {
              if !out.effects.contains(&app) {
                out.effects.push(app);
              }
            }
            for var in merged.vars {
              if !out.vars.contains(&var) {
                out.vars.push(var);
              }
            }
          } else if !out.vars.contains(var) {
            out.vars.push(var.clone());
          }
          seen.remove(id);
        },
      }
    }
    out
  }

  /// The finished form of a row: bound variables resolved, type
  /// arguments pruned, unbound variables dropped, rigid parameters
  /// kept.
  fn prune_row(&self, row: &EffectRow) -> EffectRow {
    let resolved = self.resolve_row(row);
    EffectRow {
      effects: resolved
        .effects
        .iter()
        .map(|app| EffectApp {
          decl: app.decl.clone(),
          name: app.name.clone(),
          args: app.args.iter().map(|arg| self.prune(arg)).collect(),
        })
        .collect(),
      vars: resolved
        .vars
        .iter()
        .filter(|var| matches!(var, EffectVar::Param { .. }))
        .cloned()
        .collect(),
    }
  }

  /// Binds row variable `id` to `row` (which must not contain `id`).
  /// An already-bound variable must accept the new row as well.
  fn bind_row_var(&mut self, id: u32, row: &EffectRow) -> bool {
    if self
      .resolve_row(row)
      .vars
      .iter()
      .any(|var| matches!(var, EffectVar::Var(other) if *other == id))
    {
      return false;
    }
    if let Some(existing) = self.row_subs.get(&id).cloned() {
      return self.row_assignable(&existing, row);
    }
    self.row_subs.insert(id, row.clone());
    true
  }

  /// Whether concrete effect `found` fits `expected` (same
  /// declaration, arguments assignable).
  fn app_assignable(&mut self, expected: &EffectApp, found: &EffectApp) -> bool {
    expected.decl == found.decl
      && expected.args.len() == found.args.len()
      && expected
        .args
        .iter()
        .zip(&found.args)
        .all(|(expected_arg, found_arg)| {
          let (expected_arg, found_arg) = (expected_arg.clone(), found_arg.clone());
          self.assignable_snapshot(&expected_arg, &found_arg)
        })
  }

  /// Set-based row assignability with a row variable for the open
  /// tail (ADR-0007): every concrete effect of `found` must be named
  /// by `expected` or bound into one of its row variables; a found
  /// row variable binds to what `expected` names beyond `found`; a
  /// found rigid parameter must be named by `expected` or bound into
  /// one of its variables. Extra effects in `expected` are allowed
  /// (a larger declared row).
  fn row_assignable(&mut self, expected: &EffectRow, found: &EffectRow) -> bool {
    let exp = self.resolve_row(expected);
    let fnd = self.resolve_row(found);
    let mut remaining: Vec<EffectApp> = Vec::new();
    for app in &fnd.effects {
      if !exp.effects.iter().any(|e| self.app_assignable(e, app)) {
        remaining.push(app.clone());
      }
    }
    let mut exp_vars = exp.vars.clone();
    if !remaining.is_empty() {
      if let Some(position) = exp_vars
        .iter()
        .position(|var| matches!(var, EffectVar::Var(_)))
      {
        let EffectVar::Var(vid) = exp_vars.remove(position) else {
          return false;
        };
        let mut bind = EffectRow {
          effects: remaining,
          vars: Vec::new(),
        };
        bind.vars.extend(fnd.vars);
        bind.vars.extend(exp_vars);
        return self.bind_row_var(vid, &bind);
      }
      return false;
    }
    for var in &fnd.vars {
      match var {
        EffectVar::Var(id) => {
          let id = *id;
          let rem_effects: Vec<EffectApp> = exp
            .effects
            .iter()
            .filter(|e| {
              let e = (*e).clone();
              !fnd.effects.iter().any(|f| {
                let f = f.clone();
                self.app_assignable(&e, &f)
              })
            })
            .cloned()
            .collect();
          let bind = EffectRow {
            effects: rem_effects,
            vars: exp.vars.clone(),
          };
          if !self.bind_row_var(id, &bind) {
            return false;
          }
        },
        EffectVar::Param { .. } => {
          if exp.vars.contains(var) {
            continue;
          }
          if let Some(position) = exp_vars.iter().position(|v| matches!(v, EffectVar::Var(_))) {
            let EffectVar::Var(vid) = exp_vars.remove(position) else {
              return false;
            };
            let bind = EffectRow {
              effects: Vec::new(),
              vars: vec![var.clone()],
            };
            if !self.bind_row_var(vid, &bind) {
              return false;
            }
            continue;
          }
          return false;
        },
      }
    }
    true
  }

  /// The effects (display strings) `found` performs beyond what
  /// `expected` names, for `togi/effect-mismatch` messages.
  fn extra_effect_names(&mut self, expected: &EffectRow, found: &EffectRow) -> Vec<String> {
    let exp = self.resolve_row(expected);
    let fnd = self.resolve_row(found);
    let mut names: Vec<String> = fnd
      .effects
      .iter()
      .filter(|app| !exp.effects.iter().any(|e| self.app_assignable(e, app)))
      .map(EffectApp::display)
      .collect();
    // Canonical order: non-natives first, then Async, then Js.
    let subset = EffectRow {
      effects: fnd
        .effects
        .iter()
        .filter(|app| names.contains(&app.display()))
        .cloned()
        .collect(),
      vars: Vec::new(),
    };
    names = subset
      .sorted_effects()
      .iter()
      .map(EffectApp::display)
      .collect();
    for var in &fnd.vars {
      if let EffectVar::Param { name, .. } = var
        && !exp.vars.contains(var)
      {
        names.push(name.clone());
      }
    }
    names
  }

  /// Performs one concrete effect in the current frame, unless an
  /// enclosing `handle` in this frame handles its declaration.
  fn add_effect(&mut self, app: EffectApp, at: ExprId) {
    let Some(frame) = self.effect_frames.last_mut() else {
      return;
    };
    if frame
      .handled
      .iter()
      .any(|handled| handled.contains(&app.decl))
    {
      return;
    }
    frame.performed_at.entry(app.decl.clone()).or_insert(at);
    if !frame.effects.contains(&app) {
      frame.effects.push(app);
    }
  }

  /// Performs a whole (instantiated) row in the current frame.
  fn add_row(&mut self, row: &EffectRow, at: ExprId) {
    let resolved = self.resolve_row(row);
    for app in resolved.effects {
      self.add_effect(app, at);
    }
    if let Some(frame) = self.effect_frames.last_mut() {
      for var in resolved.vars {
        if !frame.vars.contains(&var) {
          frame.vars.push(var);
        }
      }
    }
  }

  /// Whether `row` definitely contains `Async` (named concretely,
  /// not only through a variable).
  fn row_definitely_async(&self, row: &EffectRow) -> bool {
    let async_decl = DeclKey::core("Async");
    self.resolve_row(row).contains_decl(&async_decl)
  }

  /// Whether the recorded call `call_id` definitely performs `Async`.
  fn call_definitely_async(&self, call_id: ExprId) -> bool {
    self
      .call_rows
      .get(&call_id)
      .is_some_and(|row| self.row_definitely_async(row))
  }

  /// Instantiates a declared row for a use: type arguments are
  /// substituted from `map`, and rigid effect parameters owned by
  /// `owners` become fresh row variables of this checker (one
  /// variable per parameter within the instantiation, via
  /// `instantiate_row_vars`).
  fn instantiate_effect_row(
    &mut self,
    row: &EffectRow,
    owners: &[String],
    map: &BTreeMap<(String, u32), Type>,
  ) -> EffectRow {
    EffectRow {
      effects: row
        .effects
        .iter()
        .map(|app| EffectApp {
          decl: app.decl.clone(),
          name: app.name.clone(),
          args: app
            .args
            .iter()
            .map(|arg| Self::subst_params(map, arg))
            .collect(),
        })
        .collect(),
      vars: row
        .vars
        .iter()
        .map(|var| match var {
          EffectVar::Param { owner, index, name } if owners.contains(owner) => {
            let key = (owner.clone(), *index);
            let vid = if let Some(existing) = self.instantiate_row_vars.get(&key) {
              *existing
            } else {
              let fresh = self.fresh_row_var();
              self.instantiate_row_vars.insert(key, fresh);
              fresh
            };
            EffectVar::Var(vid)
          },
          other => other.clone(),
        })
        .collect(),
    }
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

  #[allow(clippy::too_many_lines, reason = "one arm per type shape")]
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
        effects: if finished {
          self.prune_row(effects)
        } else {
          // Working resolution keeps row variables convertible: expand
          // bound ones but keep unbound variables in place.
          let resolved = self.resolve_row(effects);
          EffectRow {
            effects: resolved
              .effects
              .iter()
              .map(|app| EffectApp {
                decl: app.decl.clone(),
                name: app.name.clone(),
                args: app
                  .args
                  .iter()
                  .map(|arg| self.prune_seen(arg, seen, finished))
                  .collect(),
              })
              .collect(),
            vars: resolved.vars.clone(),
          }
        },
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
      TypeData::Function {
        params,
        ret,
        effects,
      } =>
        params.iter().any(|param| self.occurs(id, param, depth + 1))
          || self.occurs(id, ret, depth + 1)
          || effects
            .effects
            .iter()
            .any(|app| app.args.iter().any(|arg| self.occurs(id, arg, depth + 1))),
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
  #[allow(
    clippy::too_many_lines,
    reason = "one arm per expected/found shape pairing"
  )]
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
    if expected == found {
      // Identical types fit trivially — in particular a variable
      // fits itself, which `bind_var` would refuse as an occurs
      // cycle (a constructor reusing the expected type's variable).
      return true;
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
          effects: ee,
        },
        TypeData::Function {
          params: fp,
          ret: fr,
          effects: fe,
        },
      ) => {
        // Parameters are contravariant: a found function must accept
        // every argument the expected type promises to pass, and may
        // declare fewer parameters than the expected type has (the
        // rest are ignored, as in TypeScript — `xs.map(UserId)`).
        let (ep, er, ee, fp, fr, fe) = (
          ep.clone(),
          er.clone(),
          ee.clone(),
          fp.clone(),
          fr.clone(),
          fe.clone(),
        );
        let shape_ok = fp.len() <= ep.len()
          && fp
            .iter()
            .zip(ep.iter())
            .all(|(f, e)| self.assignable(&f.clone(), &e.clone()))
          && self.assignable(&er, &fr);
        if !shape_ok {
          return false;
        }
        if self.row_assignable(&ee, &fe) {
          true
        } else {
          if self.effect_mismatch_extra.is_none() {
            self.effect_mismatch_extra = Some(self.extra_effect_names(&ee, &fe));
          }
          false
        }
      },
      (TypeData::Record { .. }, TypeData::Record { .. }) =>
        self.record_assignable(&expected, &found),
      (TypeData::Nominal { .. }, TypeData::Nominal { .. }) =>
        self.nominal_assignable(&expected, &found),
      // Nominal types never convert to or from records (ADR-0021):
      // structs are built with their constructor, not a literal.
      _ => expected == found,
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
    let saved_rows = self.row_subs.clone();
    let saved_next_row = self.next_row_var;
    let saved_cache = self.instantiate_row_vars.clone();
    let saved_extra = self.effect_mismatch_extra.clone();
    let ok = self.assignable(expected, found);
    if !ok {
      self.subs = saved;
      self.next_var = saved_next;
      self.row_subs = saved_rows;
      self.next_row_var = saved_next_row;
      self.instantiate_row_vars = saved_cache;
      self.effect_mismatch_extra = saved_extra;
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
  /// arguments; `None` for enums and non-nominals. Used for field
  /// access and constructor suggestions only — never for assignability
  /// (ADR-0021: a record is not a struct).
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

  /// The props a JSX component tag is checked against: its fields and
  /// whether further props are allowed (an open record parameter).
  /// A single record/struct parameter (`fn Badge(props: Props)` or
  /// `fn Badge(props: { title: String })`) gives the fields directly;
  /// any other parameter list gives one field per named parameter
  /// (`fn Badge(title: String, count: Int)`). `None` when the tag's
  /// type is not a known function (an `Extern`/variable component
  /// stays unchecked, as before).
  fn jsx_props_fields(
    &mut self,
    tag_expr: ExprId,
    resolved: &Type,
  ) -> Option<(Vec<(String, Type)>, bool)> {
    let TypeData::Function { params, .. } = resolved.data() else {
      return None;
    };
    if params.is_empty() {
      return Some((Vec::new(), false));
    }
    if params.len() == 1 {
      let param = self.resolve(&params[0]);
      match param.data() {
        TypeData::Record { fields, tail } => {
          return Some((fields.clone(), *tail != RowTail::Closed));
        },
        TypeData::Nominal { .. } => {
          if let Some(record) = self.nominal_as_record(&param)
            && let TypeData::Record { fields, .. } = record.data()
          {
            return Some((fields.clone(), false));
          }
        },
        _ => {},
      }
    }
    let segments = self.path_segments(tag_expr);
    let (sig, _) = self.resolve_callee_signature(&segments)?;
    // An unannotated parameter has no props type to check against
    // (its missing-annotation diagnostic already stands).
    if sig.params.iter().any(|param| param.ty.is_none()) {
      return None;
    }
    let fn_ty = self.instantiate_signature(&sig, None, None, None);
    let sig_params = match fn_ty.data() {
      TypeData::Function { params, .. } => params.clone(),
      _ => Vec::new(),
    };
    let fields = sig
      .params
      .iter()
      .enumerate()
      .map(|(index, param)| {
        let ty = sig_params
          .get(index)
          .cloned()
          .or_else(|| param.ty.clone())
          .unwrap_or_else(|| self.fresh());
        (param.name.clone(), ty)
      })
      .collect();
    Some((fields, false))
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
        effects: EffectRow {
          effects: effects
            .effects
            .iter()
            .map(|app| EffectApp {
              decl: app.decl.clone(),
              name: app.name.clone(),
              args: app
                .args
                .iter()
                .map(|arg| Self::subst_params(map, arg))
                .collect(),
            })
            .collect(),
          vars: effects.vars.clone(),
        },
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
        let owners = vec![only_owner.to_owned()];
        let lowered_effects = self.instantiate_effect_row(effects, &owners, map);
        Type::new(TypeData::Function {
          params: lowered_params,
          ret: Box::new(lowered_ret),
          effects: lowered_effects,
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
    // A shape-matching function mismatch is about effects alone:
    // name the extra effects under `togi/effect-mismatch`.
    if let Some(extra) = self.effect_mismatch_extra.take()
      && !extra.is_empty()
      && matches!(expected.data(), TypeData::Function { .. })
      && matches!(found.data(), TypeData::Function { .. })
    {
      self.issues.push(TypeIssue::new(
        EFFECT_MISMATCH_CODE,
        format!(
          "expected {}, found {}; the found function performs {} which the expected type does not allow",
          expected.print_abbreviated(),
          found.print_abbreviated(),
          extra.join(" + ")
        ),
        at,
      ));
      return;
    }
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

  /// The declaration a constructor candidate belongs to: the core
  /// `Option`/`Result` for the built-ins, else the enum (or struct)
  /// its local name resolves to in this module.
  fn candidate_decl(&self, target: &ConstructorTarget) -> Option<crate::ty::DeclKey> {
    match target.kind {
      ConstructorKind::Some | ConstructorKind::None => Some(crate::ty::DeclKey::core("Option")),
      ConstructorKind::Ok | ConstructorKind::Err => Some(crate::ty::DeclKey::core("Result")),
      ConstructorKind::Variant => {
        if target.enum_name.is_empty() {
          return None;
        }
        resolve_decl_for_path(
          self.db,
          self.package,
          self.file,
          std::slice::from_ref(&target.enum_name),
        )
        .map(|origin| decl_key_of(self.db, origin))
      },
      ConstructorKind::Struct => resolve_decl_for_path(
        self.db,
        self.package,
        self.file,
        std::slice::from_ref(&target.name),
      )
      .map(|origin| decl_key_of(self.db, origin)),
    }
  }

  /// The nominal declaration an expected type names: the type itself,
  /// or — for a constructor used as a function value — its return
  /// type (`xs.map(Circle)` expects `fn(Number) -> Shape`).
  fn expected_nominal_decl(&self, expected: &Type) -> Option<crate::ty::DeclKey> {
    let resolved = self.resolve(expected);
    match resolved.data() {
      TypeData::Nominal { decl, .. } => Some(decl.clone()),
      TypeData::Function { ret, .. } => match self.resolve(ret).data() {
        TypeData::Nominal { decl, .. } => Some(decl.clone()),
        _ => None,
      },
      _ => None,
    }
  }

  /// Chooses the candidate `candidates` an expected type denotes
  /// (ADR-0023): the one whose declaration the expected type names.
  /// With no expected type that disambiguates (none written, or an
  /// unbound variable / `Unknown` / `Extern` hole), the name is
  /// `togi/ambiguous-variant` and the first candidate is the fallback
  /// the choice records (emission is blocked by the diagnostic). A
  /// concrete expected type no candidate matches falls back to the
  /// first candidate too, leaving the ordinary type-mismatch
  /// diagnostic to name the expected and found types.
  fn choose_variant(
    &mut self,
    candidates: &[ConstructorTarget],
    expected: Option<&Type>,
    at: IssueAt,
    name: &str,
  ) -> ConstructorTarget {
    let first = candidates
      .first()
      .expect("a candidate set is never empty")
      .clone();
    if candidates.len() == 1 {
      return first;
    }
    if let Some(expected_ty) = expected {
      if let Some(decl) = self.expected_nominal_decl(expected_ty) {
        if let Some(found) = candidates
          .iter()
          .find(|candidate| self.candidate_decl(candidate).as_ref() == Some(&decl))
        {
          return found.clone();
        }
        return first;
      }
      let resolved = self.resolve(expected_ty);
      // A function expected type disambiguates only through a
      // concrete nominal return (`xs.map(Circle)` with the element
      // function still a fresh variable does not).
      let ret_is_open = match resolved.data() {
        TypeData::Function { ret, .. } => matches!(
          self.resolve(ret).data(),
          TypeData::Var(_) | TypeData::Extern | TypeData::Unknown | TypeData::Never
        ),
        _ => false,
      };
      let concretely_wrong = !ret_is_open
        && !matches!(
          resolved.data(),
          TypeData::Var(_) | TypeData::Extern | TypeData::Unknown | TypeData::Never
        );
      if concretely_wrong {
        return first;
      }
    }
    let listing = candidates
      .iter()
      .map(qualified_variant_name)
      .collect::<Vec<_>>()
      .join(", ");
    self.issues.push(TypeIssue::new(
      AMBIGUOUS_VARIANT_CODE,
      format!(
        "ambiguous variant `{name}`: it belongs to several enums in scope ({listing}); qualify it"
      ),
      at,
    ));
    first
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
        Item::Function(fn_item) if fn_item.name == name && !fn_item.is_method() => {
          return Some(self.module_fn_type(fn_item.id));
        },
        Item::TopLevel(top) => {
          if let Some(ty) = self.top_level_let_annotation(top.id, name) {
            return Some(ty);
          }
          // Only probe this item's inferred binding type when it
          // actually binds `name`: probing every top-level item would
          // create query dependencies the call-graph SCC cannot see
          // (and could cycle through `fn_return_type`).
          let top_body = togi_hir::function_body(self.db, self.file, top.id);
          let binds_name = top_body.statements.iter().any(|statement| {
            matches!(statement, Statement::Let { pattern, .. }
              if pattern_names(&top_body, *pattern).iter().any(|bound| bound == name))
          });
          if !binds_name {
            continue;
          }
          // An unannotated top-level `let` from an earlier item (or any
          // top-level `let` seen from a function body): reuse that
          // item's inferred binding type when it is fully determined.
          // Top-level-to-top-level lookups only go backwards in source
          // order, so this chain cannot cycle.
          if self.allows_top_infer(top.id)
            && !self.in_same_cyclic_scc(top.id)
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

  /// The call-graph components of this module, fetched lazily (see
  /// [`call_graph_sccs`]).
  fn scc_map(&mut self) -> &BTreeMap<u32, (u32, bool)> {
    self.sccs.get_or_insert_with(|| {
      call_graph_sccs(self.db, self.package, self.file)
        .into_iter()
        .map(|(index, component, cyclic)| (index, (component, cyclic)))
        .collect()
    })
  }

  /// Whether `other` shares a cyclic call-graph component with the item
  /// being checked. Such pairs must never be inferred through each
  /// other (the return type cannot be discovered mutually), which is
  /// what keeps salsa query cycles impossible here.
  fn in_same_cyclic_scc(&mut self, other: ItemId) -> bool {
    let mine = u32::try_from(self.item_id.index()).unwrap_or(u32::MAX);
    let theirs = u32::try_from(other.index()).unwrap_or(u32::MAX);
    let map = self.scc_map();
    match (map.get(&mine), map.get(&theirs)) {
      (Some((component, cyclic)), Some((other_component, _))) =>
        component == other_component && *cyclic,
      _ => false,
    }
  }

  /// Instantiates a signature into a function type: parameters and the
  /// given return type share one fresh variable per generic parameter.
  /// `given_args` (a turbofish) pins the generic parameters directly;
  /// a parameter without an annotation gets a fresh variable.
  fn instantiate_signature(
    &mut self,
    sig: &crate::signatures::FnSignature,
    ret_override: Option<&Type>,
    row_override: Option<&EffectRow>,
    given_args: Option<&[Type]>,
  ) -> Type {
    let sig = sig.clone();
    self.instantiate_row_vars.clear();
    let mut map: BTreeMap<(String, u32), Type> = BTreeMap::new();
    if let Some(given) = given_args {
      for (index, ty) in given.iter().enumerate() {
        map.insert(
          (sig.owner.clone(), u32::try_from(index).unwrap_or(u32::MAX)),
          ty.clone(),
        );
      }
    }
    let owner = sig.owner.clone();
    let mut params: Vec<Type> = Vec::new();
    for param in &sig.params {
      let ty = match &param.ty {
        Some(ty) => self.instantiate_with(&mut map, &owner, ty),
        None => self.fresh(),
      };
      params.push(ty);
    }
    let ret = match ret_override.or(sig.return_type.as_ref()) {
      Some(ty) => {
        let ty = ty.clone();
        self.instantiate_with(&mut map, &owner, &ty)
      },
      None => self.fresh(),
    };
    let owners = vec![owner.clone()];
    let row = row_override
      .or(sig.effects.as_ref())
      .map_or_else(EffectRow::empty, |declared| {
        self.instantiate_effect_row(declared, &owners, &map)
      });
    Type::function_with_effects(params, ret, row)
  }

  /// The row a same-module callee `item` should be checked against:
  /// an SCC-compute override, else its declared row, else (when the
  /// caller is not the callee itself) its inferred row from
  /// [`fn_effect_row`].
  fn callee_row(&self, sig: &crate::signatures::FnSignature, item: ItemId) -> Option<EffectRow> {
    if let Some(row) = &sig.effects {
      return Some(row.clone());
    }
    if let Some(override_row) = self
      .scc_overrides
      .as_ref()
      .and_then(|overrides| overrides.get(&item).cloned())
    {
      return Some(override_row);
    }
    if item == self.item_id {
      // A self-call: the body's own performed row already counts
      // every direct effect; the recursive call adds nothing new.
      return None;
    }
    Some(fn_effect_row(self.db, self.package, self.file, item))
  }

  /// The type of a same-module function used as a value: its annotated
  /// signature, or — when the return type is unannotated and the
  /// function is not in a recursive cycle — the inferred return type
  /// from [`fn_return_type`]. An inferred return with undetermined
  /// parts (`Unknown` after pruning) falls back to a fresh variable,
  /// as before SCC propagation existed.
  fn module_fn_type(&mut self, item: ItemId) -> Type {
    let sig = item_signature(self.db, self.package, self.file, item);
    let row = self.callee_row(&sig, item);
    if sig.return_type.is_some() || self.in_same_cyclic_scc(item) {
      return self.instantiate_signature(&sig, None, row.as_ref(), None);
    }
    match fn_return_type(self.db, self.package, self.file, item) {
      Some(ret) if !contains_unknown(&ret) =>
        self.instantiate_signature(&sig, Some(&ret), row.as_ref(), None),
      _ => self.instantiate_signature(&sig, None, row.as_ref(), None),
    }
  }

  fn signature_function_type(
    &mut self,
    sig: &crate::signatures::FnSignature,
    row_override: Option<&EffectRow>,
  ) -> Type {
    self.instantiate_signature(sig, None, row_override, None)
  }

  /// The signature of the imported function `name` refers to (traced
  /// to its origin declaration), with its origin item.
  fn imported_signature(
    &self,
    name: &str,
  ) -> Option<(crate::signatures::FnSignature, Option<(SourceFile, ItemId)>)> {
    for item in &self.tree.items {
      if let Item::Import(import) = item
        && let Some(binding) = import.bindings.iter().find(|binding| binding.local == name)
      {
        let source = import.source.as_deref()?;
        let target =
          crate::signatures::target_module(self.db, self.package, self.file.path(self.db), source)?;
        if binding.kind == togi_hir::ImportBindingKind::Namespace {
          return None;
        }
        let (origin_file, origin_name) = crate::signatures::export_origin(
          self.db,
          self.package,
          target,
          &binding.imported,
          &mut BTreeSet::new(),
        )?;
        let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
        for origin_item in &origin_tree.items {
          if let Item::Function(fn_item) = origin_item
            && fn_item.name == origin_name
            && !fn_item.is_method()
          {
            return Some((
              item_signature(self.db, self.package, origin_file, fn_item.id),
              Some((origin_file, fn_item.id)),
            ));
          }
        }
        return None;
      }
    }
    None
  }

  /// The row an imported callee performs: its declared row, else its
  /// inferred row from its origin module.
  fn imported_row(
    &self,
    sig: &crate::signatures::FnSignature,
    origin: Option<(SourceFile, ItemId)>,
  ) -> Option<EffectRow> {
    if let Some(row) = &sig.effects {
      return Some(row.clone());
    }
    origin.map(|(file, item)| fn_effect_row(self.db, self.package, file, item))
  }

  /// The function type of an imported effect operation `name`, if the
  /// import names one (`import { log } from …`).
  fn imported_operation_type(&mut self, name: &str) -> Option<Type> {
    for item in &self.tree.items {
      let Item::Import(import) = item else {
        continue;
      };
      let Some(binding) = import.bindings.iter().find(|binding| binding.local == name) else {
        continue;
      };
      if binding.kind != togi_hir::ImportBindingKind::Named {
        return None;
      }
      let source = import.source.as_deref()?;
      let target =
        crate::signatures::target_module(self.db, self.package, self.file.path(self.db), source)?;
      let (origin_file, origin_name) = crate::signatures::export_origin(
        self.db,
        self.package,
        target,
        &binding.imported,
        &mut BTreeSet::new(),
      )?;
      let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
      for origin_item in &origin_tree.items {
        if let Item::Effect(effect_item) = origin_item
          && effect_item
            .operations
            .iter()
            .any(|operation| operation.name == origin_name)
        {
          let target = OperationTarget {
            effect: effect_item.name.clone(),
            operation: origin_name.clone(),
            module: origin_file.path(self.db).to_owned(),
            item: u32::try_from(effect_item.id.index()).unwrap_or(u32::MAX),
            exported: true,
            ctl: effect_item
              .operations
              .iter()
              .find(|operation| operation.name == origin_name)
              .is_some_and(|operation| operation.ctl),
          };
          return self.operation_type(&target);
        }
      }
      return None;
    }
    None
  }

  fn import_binding_type(&mut self, name: &str) -> Option<Type> {
    if let Some((sig, origin)) = self.imported_signature(name) {
      let row = self.imported_row(&sig, origin);
      return Some(self.signature_function_type(&sig, row.as_ref()));
    }
    if let Some(ty) = self.imported_operation_type(name) {
      return Some(ty);
    }
    // An import that names no origin function (a value, a namespace, a
    // JavaScript module) is the interim `Extern`.
    for item in &self.tree.items {
      if let Item::Import(import) = item
        && import.bindings.iter().any(|binding| binding.local == name)
      {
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
      crate::signatures::DeclKind::Alias
      | crate::signatures::DeclKind::Effect
      | crate::signatures::DeclKind::EffectAlias => (String::new(), Vec::new(), Vec::new()),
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

  /// Pre-binds a block's local `fn` names to fresh variables
  /// (ticket 04 hoisting): calls before the declaration line and
  /// sibling recursion resolve against them, and each definition
  /// unifies its variable with the closure type when processed.
  fn hoist_local_fns(&mut self, statements: &[Statement]) {
    for statement in statements {
      if let Statement::LocalFn { name, .. } = statement {
        let ty = self.fresh();
        if let Some(scope) = self.scopes.last_mut()
          && !scope.contains_key(name)
        {
          scope.insert(name.clone(), ty);
        }
      }
    }
  }

  /// Types one local `fn` definition (ticket 04): parameter types are
  /// required, as for private functions; a (self-)recursive one needs
  /// a return type; the inferred closure type unifies with the
  /// hoisted variable for its name.
  fn process_local_fn(&mut self, name: &str, definition: ExprId) {
    let Some(Expr::Closure {
      params,
      return_type,
      ..
    }) = self.body.exprs.get(definition.index()).cloned()
    else {
      return;
    };
    for (index, param) in params.iter().enumerate() {
      if param.ty.is_none() {
        let message = param.pattern_text.as_ref().map_or_else(
          || {
            format!(
              "parameter `{}` needs a type annotation (write `{}: <type>`)",
              param.name, param.name
            )
          },
          |pattern| {
            format!(
              "parameter pattern `{pattern}` needs a type annotation (write `{pattern}: <type>`)"
            )
          },
        );
        self.issues.push(TypeIssue::new(
          MISSING_ANNOTATION_CODE,
          message,
          IssueAt::ClosureParam {
            expr: definition,
            index: u16::try_from(index).unwrap_or(u16::MAX),
          },
        ));
      }
    }
    if return_type.is_none() && self.local_fn_is_recursive(definition, name) {
      self.issues.push(TypeIssue::new(
        RECURSIVE_INFERENCE_CODE,
        format!("function `{name}` is recursive and needs a return type"),
        IssueAt::Expr(definition),
      ));
    }
    let ty = self.infer(definition, None);
    let variable = self
      .scopes
      .last()
      .and_then(|scope| scope.get(name).cloned());
    if let Some(variable) = &variable {
      let _ = self.assignable(variable, &ty);
    }
    if let Some(scope) = self.scopes.last_mut() {
      scope.insert(name.to_owned(), ty);
    }
  }

  /// Whether a local `fn` body references its own name (through the
  /// call-graph reference walk, with its parameters bound).
  fn local_fn_is_recursive(&self, definition: ExprId, name: &str) -> bool {
    let mut targets = BTreeMap::new();
    targets.insert(name.to_owned(), 0_usize);
    let mut edges = BTreeSet::new();
    walk_expr(
      &self.body,
      definition,
      &BTreeSet::new(),
      &targets,
      &mut edges,
      0,
    );
    edges.contains(&0)
  }

  #[allow(clippy::too_many_lines, reason = "one arm per statement kind")]
  fn process_statement(&mut self, statement: &Statement) {
    match statement {
      Statement::LocalFn { name, definition } => {
        self.process_local_fn(name, *definition);
      },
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
        self.bind_pattern(*pattern, subject.clone());
        if self.param_patterns.contains(pattern) {
          self.check_refutable_parameter(*pattern, &subject);
        }
      },
      Statement::Assign {
        target,
        operator,
        value,
      } => {
        let target_ty = self.infer(*target, None);
        // A member/index write on an `Extern` value performs `Js`
        // (reading a member does not).
        let object_id = match self.body.exprs.get(target.index()) {
          Some(Expr::Member { object, .. } | Expr::Index { object, .. }) => Some(*object),
          _ => None,
        };
        if let Some(object) = object_id
          && let Some(object_ty) = self.expr_types.get(&object).cloned()
          && self.resolve(&object_ty).is_extern()
        {
          self.add_effect(native_js_app(), *target);
        }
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
      TypeData::Array(elem) | TypeData::Set(elem) => (**elem).clone(),
      TypeData::Map(key, value) => Type::tuple(vec![(**key).clone(), (**value).clone()]),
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

  #[allow(
    clippy::too_many_lines,
    reason = "the expression dispatch, with scoped forms split out"
  )]
  fn infer_inner(&mut self, id: ExprId, expr: &Expr, expected: Option<&Type>) -> (Type, bool) {
    // A qualified method path used as a value (`Shape::area`): the
    // method's function type, `self` included.
    if let Some(ResolvedExpr::Method(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let Some(method) = self.method_decl_of(&target) else {
        return (Type::extern_(), true);
      };
      if method.file != self.file && !target.exported {
        self.issues.push(TypeIssue::new(
          NO_METHOD_CODE,
          format!("`{}` has no method `{}`", target.type_name, target.method),
          IssueAt::Expr(id),
        ));
        return (Type::extern_(), true);
      }
      let fn_ty = self.instantiate_method(&method, None, None);
      let arity = match fn_ty.data() {
        TypeData::Function { params, .. } => params
          .len()
          .saturating_sub(usize::from(method.signature.has_self)),
        _ => 0,
      };
      self.record_method_value(id, &method, None, arity);
      return (fn_ty, false);
    }
    // A classified constructor used as a value.
    if let Some(ResolvedExpr::Constructor(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let target = if let Some(candidates) = self.expr_candidates.get(&id).cloned() {
        let name = target.name.as_str();
        let chosen = self.choose_variant(&candidates, expected, IssueAt::Expr(id), name);
        self.expr_choices.insert(id, chosen.clone());
        chosen
      } else {
        target
      };
      let segments = self.path_segments(id);
      let ty = self.constructor_value_type(&target, &segments, expected);
      if target.kind == ConstructorKind::Some
        && let TypeData::Function { params, .. } = ty.data()
        && let Some(payload) = params.first()
      {
        let payload = payload.clone();
        self.some_payloads.insert(id, payload);
      }
      return (ty, false);
    }
    // An effect operation used as a value: its function type carries
    // the effect's row, so calling it later performs the effect.
    if let Some(ResolvedExpr::Operation(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let origin_file = togi_db::package_file(self.db, self.package, target.module.clone());
      if origin_file.is_some_and(|file| file != self.file) && !target.exported {
        self.issues.push(TypeIssue::new(
          NO_METHOD_CODE,
          format!(
            "`{}` has no operation `{}`",
            target.effect, target.operation
          ),
          IssueAt::Expr(id),
        ));
        return (Type::extern_(), true);
      }
      if target.ctl {
        self.effect_uses.push((
          id,
          "not supported yet: using a ctl operation as a value".to_owned(),
        ));
      }
      return (
        self.operation_type(&target).unwrap_or_else(Type::extern_),
        false,
      );
    }
    if let Some(ResolvedExpr::Number(_)) = self.resolved_exprs.get(&id) {
      return (Type::number(), false);
    }
    // A derived associated function used as a value
    // (`User::encode` handed to a higher-order function).
    if let Some(ResolvedExpr::Derived(target)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let ty = self.derived_fn_type(&target, id);
      return (ty, false);
    }
    // The `inspect` built-in used as a value.
    if matches!(
      self.resolved_exprs.get(&id),
      Some(ResolvedExpr::InspectBuiltin)
    ) && !matches!(expr, Expr::Call { .. })
    {
      let ty = Type::function(vec![self.fresh(), Type::string()], Type::unit());
      return (ty, false);
    }
    // `Map::new` / `Set::new` as a value: a nullary constructor of
    // the native collection, its type arguments still to be pinned.
    if let Some(ResolvedExpr::BuiltinNew(name)) = self.resolved_exprs.get(&id).cloned()
      && !matches!(expr, Expr::Call { .. })
    {
      let result = if name == "Map" {
        let key = self.fresh();
        let value = self.fresh();
        Type::map(key, value)
      } else {
        Type::set(self.fresh())
      };
      return (Type::function(Vec::new(), result), false);
    }
    if let Some(result) = self.infer_simple(expr, expected) {
      return result;
    }
    if let Some(result) = self.infer_postfix(id, expr, expected) {
      return result;
    }
    match expr {
      Expr::Name(name) => {
        let ty = self.lookup(name).unwrap_or_else(|| self.fresh());
        (ty, false)
      },
      Expr::Path(_) => (Type::extern_(), false),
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
        let result = self.infer_pipe(id, *left, *right, expected);
        (result, false)
      },
      Expr::New { callee, args } => (self.infer_new(id, *callee, args, expected), true),
      Expr::Match { subject, arms } => self.infer_match(id, *subject, arms, expected),
      Expr::Handle { expr, clauses } => self.infer_handle(id, *expr, clauses, expected),
      Expr::Call {
        callee,
        args,
        type_args,
        ..
      } => {
        let result = self.infer_call(id, *callee, args, type_args, expected);
        if self.call_definitely_async(id) {
          self.pending_async.insert(id);
        }
        (result, false)
      },
      Expr::Closure {
        params,
        return_type,
        effects,
        body,
      } => {
        let ty = self.infer_closure(
          id,
          params,
          *return_type,
          effects.as_deref(),
          *body,
          expected,
        );
        (ty, true)
      },
      Expr::Jsx {
        tag,
        attributes,
        children,
      } => {
        // A JSX element/fragment is a `Jsx` (ADR-0018); its tag,
        // attribute and child expressions are checked normally so their
        // effects (e.g. `Js`/`Log`) propagate. A component tag is an
        // implicit call of the component function with the props, so
        // its effect row is performed here exactly as a direct call's
        // would be (unless an enclosing `handle` handles it), and its
        // attributes are checked against the component's props type
        // (see `jsx_props_fields`) when that type is known.
        let (component_row, props, component_display) =
          if let togi_hir::JsxTag::Component(tag_expr) = tag {
            let tag_ty = self.infer(*tag_expr, None);
            let resolved = self.resolve(&tag_ty);
            let row = resolved.effect_row();
            let props = self.jsx_props_fields(*tag_expr, &resolved);
            let display = self
              .path_segments(*tag_expr)
              .last()
              .cloned()
              .unwrap_or_else(|| "component".to_owned());
            (row, props, display)
          } else {
            (None, None, String::new())
          };
        let mut provided: BTreeSet<String> = BTreeSet::new();
        let mut has_spread = false;
        for attribute in attributes {
          match attribute {
            JsxAttribute::Spread(value) => {
              has_spread = true;
              provided.clear();
              let _ = self.infer(*value, None);
            },
            JsxAttribute::Field { key, value } => {
              // `key` is the runtime's third argument, never a prop.
              if key == "key" {
                let _ = self.infer(*value, None);
                continue;
              }
              provided.insert(key.clone());
              let field_ty = props.as_ref().and_then(|(fields, _)| {
                fields
                  .iter()
                  .find(|(name, _)| name == key)
                  .map(|(_, ty)| ty.clone())
              });
              match (props.as_ref(), field_ty) {
                (_, Some(field_ty)) => {
                  let _ = self.infer(*value, Some(&field_ty));
                },
                (Some((fields, open)), None) if key == "children" => {
                  let _ = (fields, open);
                  let _ = self.infer(*value, None);
                },
                (Some((fields, false)), None) => {
                  let field_names: Vec<String> =
                    fields.iter().map(|(name, _)| name.clone()).collect();
                  let suggestion = method_suggestion(key, &field_names);
                  let suffix =
                    suggestion.map_or_else(String::new, |s| format!("; did you mean `{s}`?"));
                  let listing = field_names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                  self.issues.push(TypeIssue::new(
                    NO_FIELD_CODE,
                    format!(
                      "`{component_display}` has no prop `{key}`{suffix}; its props are {listing}"
                    ),
                    IssueAt::Expr(*value),
                  ));
                  let _ = self.infer(*value, None);
                },
                _ => {
                  let _ = self.infer(*value, None);
                },
              }
            },
          }
        }
        if !children.is_empty() {
          provided.insert("children".to_owned());
        }
        for child in children {
          self.infer(*child, None);
        }
        if let Some((fields, _)) = &props
          && !has_spread
        {
          let missing: Vec<String> = fields
            .iter()
            .filter(|(name, ty)| !provided.contains(name) && !self.resolve(ty).may_be_empty())
            .map(|(name, _)| name.clone())
            .collect();
          if !missing.is_empty() {
            let listing = missing
              .iter()
              .map(|name| format!("`{name}`"))
              .collect::<Vec<_>>()
              .join(", ");
            let plural = if missing.len() == 1 { "prop" } else { "props" };
            self.issues.push(TypeIssue::new(
              NO_FIELD_CODE,
              format!("`{component_display}` is missing required {plural} {listing}"),
              IssueAt::Expr(id),
            ));
          }
        }
        if let Some(row) = component_row {
          self.call_rows.insert(id, row.clone());
          self.add_row(&row, id);
        }
        (Type::jsx(), false)
      },
      Expr::Block { statements, tail } => self.infer_block(statements, *tail, expected),
      // The simple shapes above are handled by `infer_simple`;
      // this arm keeps the match exhaustive (and covers Unsupported).
      _ => (Type::extern_(), true),
    }
  }

  /// The postfix shapes (`?`, `.try`, `.await`, `return`, `break`,
  /// member access), split out of `infer_inner` like `infer_simple`.
  fn infer_postfix(
    &mut self,
    id: ExprId,
    expr: &Expr,
    expected: Option<&Type>,
  ) -> Option<(Type, bool)> {
    let result = match expr {
      Expr::Propagate(inner) => {
        let operand = self.infer(*inner, None);
        (self.propagate_result(id, *inner, &operand), false)
      },
      // ADR-0013: anything thrown becomes the `Unknown` error slot.
      Expr::Try(inner) => {
        let operand = self.infer(*inner, None);
        (Type::result(operand, Type::unknown()), false)
      },
      Expr::Await(inner) => {
        let operand = self.infer(*inner, None);
        let result = self.await_result(&operand);
        // The `.await` rule (ADR-0007): a definitely-async call must
        // be awaited (here it is), a `Promise`/`Extern` value may be,
        // anything else is needless. Awaiting performs `Async`.
        let was_pending = self.pending_async.remove(inner);
        let resolved = self.resolve(&operand);
        let awaitable = was_pending
          || matches!(resolved.data(), TypeData::Promise(_))
          || resolved.is_extern()
          || type_mentions_extern(&resolved);
        if awaitable {
          self.add_effect(native_async_app(), id);
        } else {
          self.issues.push(TypeIssue::new(
            NEEDLESS_AWAIT_CODE,
            format!(
              "`.await` on a value of type {}; only a Promise or a call that definitely performs `Async` needs `.await`",
              resolved.print_abbreviated()
            ),
            IssueAt::Expr(id),
          ));
        }
        (result, false)
      },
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
      Expr::Return(value) => {
        self.infer_return(*value);
        (Type::never(), true)
      },
      Expr::Break | Expr::Continue => (Type::never(), true),
      Expr::Member { object, name } => {
        let object_ty = self.infer(*object, None);
        // Access prefers a field over a same-named method; a method
        // with no field twin is a bound function value.
        self
          .member_method_value(id, *object, &object_ty, name)
          .map_or_else(
            || {
              let result = self.member_result(&object_ty, name);
              self.check_no_field(id, &object_ty, name);
              (result, false)
            },
            |ty| (ty, false),
          )
      },
      _ => return None,
    };
    Some(result)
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
        // A range as a value is an `Array<Int>` needing `Int` bounds
        // (the `for` form lowers elsewhere and never reaches here).
        let start_ty = self.infer(*start, None);
        let end_ty = self.infer(*end, None);
        self.check_int(*start, &start_ty);
        self.check_int(*end, &end_ty);
        (Type::array(Type::int()), false)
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
      // Heterogeneous elements join to `Unknown` rather than error:
      // togi has no general unions yet, and mixed arrays handed to
      // JavaScript (`['a', 1]`, `[shape, item]`) are legitimate.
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
      result = Some(if expected.is_some() {
        self.join_types(&then_ty, &else_ty)
      } else {
        self.unify_branch(else_id, &then_ty, &else_ty)
      });
    }
    (result.unwrap_or_else(Type::unit), expected.is_some())
  }

  fn infer_match(
    &mut self,
    match_id: ExprId,
    subject: ExprId,
    arms: &[togi_hir::MatchArm],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let subject_ty = self.infer(subject, None);
    // Branch disagreement is an error only for a concrete subject:
    // matching an `Unknown` is dynamic dispatch, whose arms may
    // legitimately produce different shapes (they join to `Unknown`).
    let strict = !matches!(
      self.resolve(&subject_ty).data(),
      TypeData::Unknown | TypeData::Extern | TypeData::Var(_) | TypeData::Never
    );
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
        |current| {
          if expected.is_some() || !strict {
            self.join_types(&current, &body_ty)
          } else {
            self.unify_branch(arm.body, &current, &body_ty)
          }
        },
      ));
    }
    self.analyze_match(match_id, &subject_ty, arms);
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

  /// The function type of a built-in collection member from the spec
  /// table (`Array`/`String`/`Map`/`Set` members with JavaScript's own
  /// names and shapes, ADR-0024), or `None` outside the table — those
  /// members stay `Extern` (unchecked) this round.
  fn member_function_type(&mut self, receiver: &Type, name: &str) -> Option<Type> {
    let pruned = self.resolve(receiver);
    let function = |params: Vec<Type>, ret: Type| Some(Type::function(params, ret));
    match pruned.data().clone() {
      TypeData::Array(elem) => self.array_member_type((*elem).clone(), name),
      TypeData::Str => match name {
        "split" => function(vec![Type::string()], Type::array(Type::string())),
        "trim" | "trimStart" | "trimEnd" | "toUpperCase" | "toLowerCase" =>
          function(Vec::new(), Type::string()),
        "startsWith" | "endsWith" | "includes" => function(vec![Type::string()], Type::bool_()),
        "indexOf" => function(vec![Type::string()], Type::int()),
        "replace" | "replaceAll" => function(vec![Type::string(), Type::string()], Type::string()),
        "padStart" | "padEnd" => function(vec![Type::int(), Type::string()], Type::string()),
        "repeat" | "charAt" => function(vec![Type::int()], Type::string()),
        "substring" | "slice" => function(vec![Type::int(), Type::int()], Type::string()),
        // JavaScript returns `NaN` out of range, and `NaN` is a
        // `Number`, not an `Int` (ADR-0017).
        "charCodeAt" => function(vec![Type::int()], Type::number()),
        "at" => function(vec![Type::int()], Type::option(Type::string())),
        "concat" => function(vec![Type::string()], Type::string()),
        _ => None,
      },
      TypeData::Map(key, value) => {
        let (key, value) = ((*key).clone(), (*value).clone());
        match name {
          "get" => function(vec![key], Type::option(value)),
          "set" => function(vec![key.clone(), value.clone()], Type::map(key, value)),
          "has" | "delete" => function(vec![key], Type::bool_()),
          "clear" => function(Vec::new(), Type::unit()),
          // JavaScript iterators have no togi type: honestly `Extern`.
          "keys" | "values" | "entries" => function(Vec::new(), Type::extern_()),
          _ => None,
        }
      },
      TypeData::Set(elem) => {
        let elem = (*elem).clone();
        match name {
          "add" => function(vec![elem.clone()], Type::set(elem)),
          "clear" => function(Vec::new(), Type::unit()),
          "has" | "delete" => function(vec![elem], Type::bool_()),
          // JavaScript iterators have no togi type: honestly `Extern`
          // (as for `Map` above).
          "keys" | "values" | "entries" => function(Vec::new(), Type::extern_()),
          _ => None,
        }
      },
      _ => None,
    }
  }

  /// The `Array<T>` rows of the built-in member table.
  fn array_member_type(&mut self, elem: Type, name: &str) -> Option<Type> {
    let function = |params: Vec<Type>, ret: Type| Some(Type::function(params, ret));
    let array_ty = Type::array(elem.clone());
    // Callbacks are effect-polymorphic: their row is a fresh row
    // variable the performed-effects accumulator reads back after
    // the argument is checked (ADR-0007).
    let pred = Type::function_with_effects(
      vec![elem.clone(), Type::int(), array_ty.clone()],
      Type::bool_(),
      self.fresh_callback_row(),
    );
    let cmp = Type::function_with_effects(
      vec![elem.clone(), elem.clone()],
      Type::number(),
      self.fresh_callback_row(),
    );
    match name {
      "map" => {
        let out = self.fresh();
        function(
          vec![Type::function_with_effects(
            vec![elem, Type::int(), array_ty],
            out.clone(),
            self.fresh_callback_row(),
          )],
          Type::array(out),
        )
      },
      "filter" => function(vec![pred], array_ty),
      "find" | "findLast" => function(vec![pred], Type::option(elem)),
      "findIndex" | "findLastIndex" => function(vec![pred], Type::int()),
      "some" | "every" => function(vec![pred], Type::bool_()),
      "flatMap" => {
        let out = self.fresh();
        function(
          vec![Type::function_with_effects(
            vec![elem, Type::int(), array_ty],
            Type::array(out.clone()),
            self.fresh_callback_row(),
          )],
          Type::array(out),
        )
      },
      "flat" => {
        let inner = match self.resolve(&elem).data().clone() {
          TypeData::Array(inner_ty) => *inner_ty,
          TypeData::Var(id) => {
            let out = self.fresh();
            let elem_array = Type::array(out.clone());
            let _ = self.bind_var(id, &elem_array);
            out
          },
          _ => Type::unknown(),
        };
        function(Vec::new(), Type::array(inner))
      },
      "forEach" => {
        let out = self.fresh();
        function(
          vec![Type::function_with_effects(
            vec![elem, Type::int(), array_ty],
            out,
            self.fresh_callback_row(),
          )],
          Type::unit(),
        )
      },
      "includes" => function(vec![elem], Type::bool_()),
      "indexOf" | "push" => function(vec![elem], Type::int()),
      "join" => function(vec![Type::string()], Type::string()),
      "slice" => function(vec![Type::int(), Type::int()], array_ty),
      "concat" => function(vec![array_ty.clone()], array_ty),
      "pop" => function(Vec::new(), Type::option(elem)),
      "at" => function(vec![Type::int()], Type::option(elem)),
      "reduce" | "reduceRight" => {
        let acc = self.fresh();
        function(
          vec![
            Type::function_with_effects(
              vec![acc.clone(), elem, Type::int(), array_ty],
              acc.clone(),
              self.fresh_callback_row(),
            ),
            acc.clone(),
          ],
          acc,
        )
      },
      "sort" | "toSorted" => function(vec![cmp], array_ty),
      // JavaScript iterators have no togi type: honestly `Extern`
      // (as for `Map`/`Set`).
      "entries" | "keys" | "values" => function(Vec::new(), Type::extern_()),
      "toReversed" | "reverse" => function(Vec::new(), array_ty),
      _ => None,
    }
  }

  /// The field names a receiver type is known to have, with the
  /// spelling a `togi/no-field` message uses for it: a record type's
  /// declared fields, or a nominal struct's. `None` for every other
  /// receiver (enums search their variants leniently, `Extern` /
  /// `Unknown` / variables are the interim hole, collections and the
  /// core types have their own member tables).
  fn known_field_names(&mut self, object_ty: &Type) -> Option<(String, Vec<String>)> {
    let pruned = self.resolve(object_ty);
    match pruned.data().clone() {
      TypeData::Record { fields, .. } => Some((
        "record".to_owned(),
        fields.into_iter().map(|(name, _)| name).collect(),
      )),
      TypeData::Nominal { name, .. } => {
        let record = self.nominal_as_record(&pruned)?;
        let fields = match record.data() {
          TypeData::Record { fields, .. } => fields
            .iter()
            .map(|(field_name, _)| field_name.clone())
            .collect(),
          _ => Vec::new(),
        };
        Some((format!("`{name}`"), fields))
      },
      _ => None,
    }
  }

  /// Reports `togi/no-field` (with a did-you-mean over the known
  /// fields) when a member access or call names no field of a
  /// receiver whose fields are known — the misspelling a newcomer
  /// meets as a silent `undefined` at runtime today.
  fn check_no_field(&mut self, id: ExprId, object_ty: &Type, name: &str) {
    let Some((display, fields)) = self.known_field_names(object_ty) else {
      return;
    };
    if fields.iter().any(|field| field == name) {
      return;
    }
    let suggestion = method_suggestion(name, &fields);
    let suffix = match suggestion {
      Some(suggestion) => format!("; did you mean `{suggestion}`?"),
      // No close field: name the fields that do exist, when the
      // list is short enough to read at a glance.
      None if fields.len() <= 8 => format!(
        "; its fields are {}",
        fields
          .iter()
          .map(|field| format!("`{field}`"))
          .collect::<Vec<_>>()
          .join(", ")
      ),
      None => String::new(),
    };
    self.issues.push(TypeIssue::new(
      NO_FIELD_CODE,
      format!("{display} has no field `{name}`{suffix}"),
      IssueAt::Expr(id),
    ));
  }

  fn member_result(&mut self, object_ty: &Type, name: &str) -> Type {
    let pruned = self.resolve(object_ty);
    match pruned.data() {
      TypeData::Array(_) | TypeData::Str | TypeData::Map(..) | TypeData::Set(_) => {
        let sized = (name == "length"
          && matches!(pruned.data(), TypeData::Array(_) | TypeData::Str))
          || (name == "size" && matches!(pruned.data(), TypeData::Map(..) | TypeData::Set(_)));
        if sized {
          Type::int()
        } else {
          self
            .member_function_type(&pruned, name)
            .unwrap_or_else(Type::extern_)
        }
      },
      TypeData::Record { fields, .. } => fields
        .iter()
        .find(|(field_name, _)| field_name == name)
        .map_or_else(Type::extern_, |(_, ty)| ty.clone()),
      TypeData::Nominal { decl, args, .. } => {
        let (decl, args) = (decl.clone(), args.clone());
        if decl.module == "core" && decl.name == "Result" {
          return match name {
            "isOk" | "isErr" => Type::bool_(),
            "ok" => Type::option(args.first().cloned().unwrap_or_else(Type::unknown)),
            "err" => Type::option(args.get(1).cloned().unwrap_or_else(Type::unknown)),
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

  /// For a nominal struct type: its name and the constructor-call
  /// spelling (`User { name: …, age: … }`, or `UserId(…)` for a
  /// single unnamed field) used in diagnostics. `None`
  /// for enums, core types and non-nominals.
  fn nominal_struct_constructor(&self, ty: &Type) -> Option<(String, String)> {
    let (decl, name) = match ty.data() {
      TypeData::Nominal { decl, name, .. } => (decl.clone(), name.clone()),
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
    let parts: Vec<String> = fields
      .fields
      .iter()
      .map(|field| {
        field
          .name
          .as_ref()
          .map_or_else(|| "…".to_owned(), |field_name| format!("{field_name}: …"))
      })
      .collect();
    let all_named =
      !fields.fields.is_empty() && fields.fields.iter().all(|field| field.name.is_some());
    if all_named {
      Some((name.clone(), format!("{name} {{ {} }}", parts.join(", "))))
    } else {
      Some((name.clone(), format!("{name}({})", parts.join(", "))))
    }
  }

  fn infer_record(
    &mut self,
    id: ExprId,
    fields: &[RecordField],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let expected_resolved = expected.map(|ty| self.resolve(ty));
    let expected_record = expected_resolved
      .as_ref()
      .and_then(|pruned| match pruned.data() {
        TypeData::Record { .. } => Some(pruned.clone()),
        _ => None,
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
    let mut has_spread = false;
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
          has_spread = true;
          let _ = self.infer(*spread_id, None);
        },
      }
    }
    let record_ty = Type::record(lowered);
    // A fresh literal missing a field the expected record type
    // declares (a spread may supply it): the named missing-field
    // error, instead of silence — this literal is not re-checked
    // against the expected type below.
    if let Some(expected_ty) = &expected_record {
      self.check_record_missing(id, &record_ty, expected_ty, &expected_fields, has_spread);
    }
    // A record literal where a struct is expected: suggest the
    // constructor instead of a bare mismatch (ADR-0021).
    if let Some(expected_ty) = &expected_resolved
      && let Some((name, constructor)) = self.nominal_struct_constructor(expected_ty)
    {
      let expected_ty = expected_ty.clone();
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {}, found {}; construct a {name} with `{constructor}`",
          expected_ty.print_abbreviated(),
          record_ty.print_abbreviated(),
        ),
        IssueAt::Expr(id),
      ));
      return (record_ty, true);
    }
    (record_ty, expected_record.is_some())
  }

  /// Reports `togi/no-field` for each field `expected` declares
  /// that the fresh literal `record_ty` does not provide (a spread
  /// in the literal may supply them).
  fn check_record_missing(
    &mut self,
    id: ExprId,
    record_ty: &Type,
    expected: &Type,
    expected_fields: &BTreeMap<String, Type>,
    has_spread: bool,
  ) {
    if has_spread {
      return;
    }
    let provided: BTreeSet<&str> = match record_ty.data() {
      TypeData::Record { fields, .. } => fields.iter().map(|(name, _)| name.as_str()).collect(),
      _ => BTreeSet::new(),
    };
    let missing: Vec<String> = expected_fields
      .keys()
      .filter(|name| !provided.contains(name.as_str()))
      .cloned()
      .collect();
    if missing.is_empty() {
      return;
    }
    let listing = missing
      .iter()
      .map(|name| format!("`{name}`"))
      .collect::<Vec<_>>()
      .join(", ");
    let plural = if missing.len() == 1 {
      "field"
    } else {
      "fields"
    };
    self.issues.push(TypeIssue::new(
      NO_FIELD_CODE,
      format!(
        "record literal is missing {plural} {listing} (expected by `{}`)",
        expected.print_abbreviated()
      ),
      IssueAt::Expr(id),
    ));
  }

  #[allow(
    clippy::too_many_lines,
    reason = "closure typing: parameters, body frame, declared/expected rows"
  )]
  fn infer_closure(
    &mut self,
    id: ExprId,
    params: &[togi_hir::Param],
    return_type: Option<HirTypeId>,
    effects: Option<&[togi_hir::EffectTermHir]>,
    body_id: ExprId,
    expected: Option<&Type>,
  ) -> Type {
    let expected_fn = expected.and_then(|ty| {
      let pruned = self.resolve(ty);
      match pruned.data().clone() {
        TypeData::Function {
          params,
          ret,
          effects,
        } => Some((params, (*ret).clone(), effects)),
        _ => None,
      }
    });
    let declared_row = effects.map(|terms| {
      let shim = ModuleItemTree {
        items: self.tree.items.clone(),
        types: self.body.types.clone(),
      };
      let generics = body_generics(&self.signature);
      let mut ctx = LowerCtx::for_body(
        self.db,
        self.package,
        self.file,
        generics,
        IssueAt::Expr(id),
      );
      let row = ctx.lower_effect_row(&shim, self.file, terms);
      ctx.issues.iter().for_each(|issue| {
        if !self.issues.contains(issue) {
          self.issues.push(issue.clone());
        }
      });
      row
    });
    let mut scope: BTreeMap<String, Type> = BTreeMap::new();
    let mut param_tys: Vec<Type> = Vec::new();
    for (index, param) in params.iter().enumerate() {
      let ty = if let Some(ty_id) = param.ty {
        self.body_type(ty_id, true, IssueAt::ClosureParam {
          expr: id,
          index: u16::try_from(index).unwrap_or(u16::MAX),
        })
      } else if let Some((expected_params, _, _)) = &expected_fn
        && let Some(ty) = expected_params.get(index)
      {
        ty.clone()
      } else {
        self.fresh()
      };
      scope.insert(param.name.clone(), ty.clone());
      param_tys.push(ty);
      if let Some(pattern) = param.pattern {
        self.param_patterns.insert(pattern);
      }
    }
    let annotated_ret = return_type
      .map(|ty_id| self.body_type(ty_id, false, IssueAt::ClosureParam { expr: id, index: 0 }));
    let ret_ty = annotated_ret
      .clone()
      .or_else(|| expected_fn.as_ref().map(|(_, ret, _)| ret.clone()))
      .unwrap_or_else(|| self.fresh());
    self.scopes.push(scope);
    self.return_stack.push(ret_ty.clone());
    // A closure gets a fresh row variable's worth of frame: what its
    // body performs is the closure's own row (generalised for named
    // functions only, ADR-0007).
    self.effect_frames.push(EffectFrame::default());
    if annotated_ret.is_some() || expected_fn.is_some() {
      let _ = self.infer(body_id, Some(&ret_ty));
    } else {
      let body_ty = self.infer(body_id, None);
      let _ = self.assignable(&ret_ty, &body_ty);
    }
    let performed = self.effect_frames.pop().unwrap_or_default();
    self.return_stack.pop();
    self.scopes.pop();
    let performed_row = EffectRow {
      effects: performed.effects,
      vars: performed.vars,
    };
    let closure_row = match &declared_row {
      Some(declared) => {
        if !row_subset_decl(&self.prune_row(&performed_row), declared) {
          let extra = self.extra_effect_names(declared, &performed_row);
          self.issues.push(TypeIssue::new(
            EFFECT_MISMATCH_CODE,
            format!(
              "this closure performs {} which its declared row `with {}` does not allow",
              extra.join(" + "),
              declared.display()
            ),
            IssueAt::Expr(id),
          ));
        }
        declared.clone()
      },
      None => performed_row,
    };
    if let Some((_, _, expected_row)) = &expected_fn
      && !self.row_assignable(expected_row, &closure_row)
    {
      let extra = self.extra_effect_names(expected_row, &closure_row);
      let expected_text =
        expected.map_or_else(String::new, |ty| self.prune(ty).print_abbreviated());
      self.issues.push(TypeIssue::new(
        EFFECT_MISMATCH_CODE,
        format!(
          "expected {expected_text}, found a function performing {}; the expected type does not allow {}",
          closure_row.display(),
          extra.join(" + ")
        ),
        IssueAt::Expr(id),
      ));
    }
    Type::function_with_effects(param_tys, ret_ty, closure_row)
  }

  /// Types `handle expr { clauses }` (ADR-0007): the handled
  /// expression is checked with the handled effects available (they
  /// do not join the enclosing row), every operation of each handled
  /// effect must have a clause, clause bodies are ordinary code of
  /// the enclosing function (their effects join its row), and a
  /// `return` clause transforms the result. Codegen emits it by
  /// evidence passing (ADR-0007) from the recorded clause effects.
  #[allow(
    clippy::too_many_lines,
    reason = "clause resolution, coverage check, and clause-body typing in one pass"
  )]
  fn infer_handle(
    &mut self,
    id: ExprId,
    expr: ExprId,
    clauses: &[HandlerClause],
    expected: Option<&Type>,
  ) -> (Type, bool) {
    let mut resolved: Vec<ResolvedClause> = Vec::new();
    let mut clause_effects: Vec<(String, String)> = Vec::new();
    let mut ctl_clause_effects: Vec<(String, String)> = Vec::new();
    let mut handled: Vec<DeclKey> = Vec::new();
    let mut return_clause: Option<&HandlerClause> = None;
    for clause in clauses {
      match clause {
        HandlerClause::Operation { name, params, body } => {
          if name == "Async" || name == "Js" {
            self.issues.push(TypeIssue::new(
              TYPE_MISMATCH_CODE,
              format!("`{name}` is a native effect and cannot be handled"),
              IssueAt::Expr(id),
            ));
            continue;
          }
          let candidates = self.effects_for_operation(name);
          if candidates.is_empty() {
            self.issues.push(TypeIssue::new(
              TYPE_MISMATCH_CODE,
              format!("handler clause `{name}` names no operation of any effect in scope"),
              IssueAt::Expr(id),
            ));
            continue;
          }
          if candidates.len() > 1 {
            let listing = candidates
              .iter()
              .map(|(decl, _, _)| format!("{}::{name}", decl.name))
              .collect::<Vec<_>>()
              .join(", ");
            self.issues.push(TypeIssue::new(
              AMBIGUOUS_OPERATION_CODE,
              format!(
                "ambiguous operation `{name}` in handler clause: it belongs to several effects in scope ({listing})"
              ),
              IssueAt::Expr(id),
            ));
          }
          let (decl, _, _) = candidates[0].clone();
          clause_effects.push((decl.name.clone(), name.clone()));
          let Some(operation) = decl
            .operations
            .iter()
            .find(|operation| operation.name == *name)
            .cloned()
          else {
            continue;
          };
          if operation.ctl {
            ctl_clause_effects.push((decl.name.clone(), name.clone()));
          }
          if !handled.contains(&decl.decl) {
            handled.push(decl.decl.clone());
          }
          resolved.push(ResolvedClause {
            decl,
            operation,
            params: params.clone(),
            body: *body,
          });
        },
        HandlerClause::Return { .. } =>
          if return_clause.is_none() {
            return_clause = Some(clause);
          },
      }
    }
    if !clause_effects.is_empty() {
      self.handle_effects.insert(id, clause_effects);
    }
    if !ctl_clause_effects.is_empty() {
      self.ctl_handle_effects.insert(id, ctl_clause_effects);
    }
    // Two different effects sharing one name cannot both be handled
    // here: the handlers object is keyed by effect name (ADR-0007).
    for (index, first) in handled.iter().enumerate() {
      if let Some(second) = handled[index + 1 ..]
        .iter()
        .find(|second| second.name == first.name && *second != first)
      {
        self.issues.push(TypeIssue::new(
          EFFECT_NAME_CLASH_CODE,
          format!(
            "two different effects are both named `{}` (`{}`, `{}`) in one row; handlers are keyed by effect name",
            first.name, first.module, second.module
          ),
          IssueAt::Expr(id),
        ));
        break;
      }
    }
    // Every operation of each handled effect must be covered.
    let mut seen_effects: Vec<DeclKey> = Vec::new();
    for clause in &resolved {
      if seen_effects.contains(&clause.decl.decl) {
        continue;
      }
      seen_effects.push(clause.decl.decl.clone());
      for operation in &clause.decl.operations {
        if !resolved.iter().any(|candidate| {
          candidate.decl.decl == clause.decl.decl && candidate.operation.name == operation.name
        }) {
          self.issues.push(TypeIssue::new(
            MISSING_HANDLER_CLAUSE_CODE,
            format!(
              "handler for `{}` is missing a clause for operation `{}`",
              clause.decl.name, operation.name
            ),
            IssueAt::Expr(id),
          ));
        }
      }
    }
    let handled_set: BTreeSet<DeclKey> = handled.iter().cloned().collect();
    if let Some(frame) = self.effect_frames.last_mut() {
      frame.handled.push(handled_set);
    }
    let expr_ty = self.infer(expr, None);
    if let Some(frame) = self.effect_frames.last_mut() {
      frame.handled.pop();
    }
    // The result type `R` of the whole `handle`: the `return` clause's
    // result type when one is present (the expected type, else fresh),
    // else the expected type, else the handled expression's type. A
    // `ctl` clause body has type `R` (ADR-0016): `resume` — bound in
    // its scope as `fn(OpRet) -> R` — continues the computation and
    // yields the final `R`, while returning without calling it aborts
    // the `handle` with the clause's value.
    let return_ret_ty = return_clause.map(|_| expected.cloned().unwrap_or_else(|| self.fresh()));
    let handle_result_ty = return_ret_ty
      .clone()
      .unwrap_or_else(|| expected.cloned().unwrap_or_else(|| expr_ty.clone()));
    // Clause bodies: ordinary code of the enclosing function.
    for clause in &resolved {
      self.instantiate_row_vars.clear();
      let map = self.instantiate_params(&clause.decl.owner, &clause.decl.generic_params, &[]);
      let ret_ty = Self::subst_params(&map, &clause.operation.ret);
      self.scopes.push(BTreeMap::new());
      for (index, param) in clause.params.iter().enumerate() {
        let op_ty = clause
          .operation
          .params
          .get(index)
          .map_or_else(Type::unknown, |param_ty| Self::subst_params(&map, param_ty));
        let ty = param.ty.map_or(op_ty, |ty_id| {
          self.body_type(ty_id, true, IssueAt::Expr(clause.body))
        });
        if let Some(scope) = self.scopes.last_mut() {
          scope.insert(param.name.clone(), ty);
        }
      }
      if clause.operation.ctl
        && !clause.params.iter().any(|param| param.name == "resume")
        && let Some(scope) = self.scopes.last_mut()
      {
        scope.insert(
          "resume".to_owned(),
          Type::function(vec![ret_ty.clone()], handle_result_ty.clone()),
        );
      }
      // A clause written for fewer parameters than the operation has
      // still binds the rest (by position in the signature there are
      // none to name); extra written parameters are fresh above. An
      // `fn` clause body's type is the operation's return type; a
      // `ctl` clause body's type is the `handle` result `R`.
      let body_expected = if clause.operation.ctl {
        handle_result_ty.clone()
      } else {
        ret_ty
      };
      let _ = self.infer(clause.body, Some(&body_expected));
      self.scopes.pop();
    }
    let result = match return_clause {
      Some(HandlerClause::Return { params, body }) => {
        let ret_ty =
          return_ret_ty.unwrap_or_else(|| expected.cloned().unwrap_or_else(|| self.fresh()));
        self.scopes.push(BTreeMap::new());
        for (index, param) in params.iter().enumerate() {
          let ty = if let Some(ty_id) = param.ty {
            self.body_type(ty_id, true, IssueAt::Expr(*body))
          } else if index == 0 {
            expr_ty.clone()
          } else {
            self.fresh()
          };
          if let Some(scope) = self.scopes.last_mut() {
            scope.insert(param.name.clone(), ty);
          }
        }
        let body_ty = self.infer(*body, Some(&ret_ty));
        self.scopes.pop();
        let _ = self.assignable(&ret_ty, &body_ty);
        ret_ty
      },
      _ => expr_ty,
    };
    (result, false)
  }

  fn infer_pipe(
    &mut self,
    pipe_id: ExprId,
    left: ExprId,
    right: ExprId,
    expected: Option<&Type>,
  ) -> Type {
    let right_expr = self.body.exprs.get(right.index()).cloned();
    if let Some(Expr::Call {
      callee,
      args,
      type_args,
      ..
    }) = right_expr
    {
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
      let result = self.apply_call(right, callee, &arg_refs, &type_args, expected);
      if self.call_definitely_async(right) {
        self.pending_async.insert(pipe_id);
      }
      return result;
    }
    let arg_refs = [ArgRef {
      expr: left,
      named: None,
      spread: false,
    }];
    let result = self.apply_call(right, right, &arg_refs, &[], expected);
    if self.call_definitely_async(right) {
      self.pending_async.insert(pipe_id);
    }
    result
  }

  fn infer_call(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    args: &[CallArg],
    type_args: &[HirTypeId],
    expected: Option<&Type>,
  ) -> Type {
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
    self.apply_call(call_id, callee, &arg_refs, type_args, expected)
  }

  fn apply_call(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
    expected: Option<&Type>,
  ) -> Type {
    if let Some(ResolvedExpr::Constructor(target)) = self.resolved_exprs.get(&callee).cloned() {
      // A bare variant several enums provide: the expected type of
      // the whole call is what chooses among the candidates
      // (ADR-0023); a qualified or unique constructor records no
      // candidates and is used as resolved.
      let target = if let Some(candidates) = self.expr_candidates.get(&callee).cloned() {
        let name = target.name.as_str();
        let chosen = self.choose_variant(&candidates, expected, IssueAt::Expr(callee), name);
        self.expr_choices.insert(callee, chosen.clone());
        chosen
      } else {
        target
      };
      let segments = self.path_segments(callee);
      let result = self.constructor_call(call_id, &target, &segments, arg_refs, expected);
      if target.kind == ConstructorKind::Some
        && let Some(inner) = result.option_inner()
      {
        self.some_payloads.insert(call_id, inner);
      }
      return result;
    }
    if let Some(ResolvedExpr::Never(_)) = self.resolved_exprs.get(&callee) {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::never();
    }
    // An effect operation call (`log(…)` performs `Log.log`).
    if let Some(ResolvedExpr::Operation(target)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_operation(call_id, callee, &target, arg_refs);
    }
    // A qualified method path (`Shape::area(…)`).
    if let Some(ResolvedExpr::Method(target)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_method_path(call_id, callee, &target, arg_refs, type_args);
    }
    // A derived associated function (`User::encode(…)`, ADR-0009).
    if let Some(ResolvedExpr::Derived(target)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_derived(call_id, callee, &target, arg_refs);
    }
    // The `inspect(value, expected)` built-in (ADR-0032).
    if matches!(
      self.resolved_exprs.get(&callee),
      Some(ResolvedExpr::InspectBuiltin)
    ) {
      return self.apply_inspect(call_id, callee, arg_refs);
    }
    // The built-in associated constructors (`Map::new()` /
    // `Set::new()`, ADR-0024's native collections).
    if let Some(ResolvedExpr::BuiltinNew(name)) = self.resolved_exprs.get(&callee).cloned() {
      return self.apply_builtin_new(call_id, callee, &name, arg_refs, type_args);
    }
    // The built-in `decode::<T>(raw)` (ADR-0009's inline form): a bare
    // `decode` name resolution did not bind (a local or module-level
    // `decode` shadows it and takes the ordinary paths below).
    if let Some(result) = self.apply_decode_builtin(call_id, callee, arg_refs, type_args) {
      return result;
    }
    // A turbofish pins a generic function's type arguments instead of
    // inferring them from the arguments.
    if !type_args.is_empty()
      && let Some(result) = self.apply_turbofish(call_id, callee, arg_refs, type_args)
    {
      return result;
    }
    // A member callee: infer the receiver once. A user method on a
    // nominal receiver wins over the intrinsic and built-in tables
    // (and over a same-named field of function type, for calls); a
    // built-in collection member (the spec table) applies leniently
    // — JavaScript's optional trailing arguments may simply be absent.
    if let Some(Expr::Member { object, name }) = self.body.exprs.get(callee.index()).cloned() {
      let object_ty = self.infer(object, None);
      if let Some(result) = self.apply_method_member(
        call_id, callee, object, &name, &object_ty, arg_refs, type_args,
      ) {
        return result;
      }
      if let Some(result) =
        self.apply_intrinsic(call_id, callee, &name, &object_ty, arg_refs, expected)
      {
        return result;
      }
      if let Some(fn_ty) = self.member_function_type(&object_ty, &name) {
        self.expr_types.insert(callee, fn_ty.clone());
        return self.apply_builtin_member(call_id, &fn_ty, arg_refs);
      }
      self.check_no_field(callee, &object_ty, &name);
      let member_ty = self.member_result(&object_ty, &name);
      self.expr_types.insert(callee, member_ty.clone());
      return self.apply_function(call_id, callee, &member_ty, arg_refs, None);
    }
    // A directly applied closure: see `apply_direct_closure`.
    if type_args.is_empty()
      && let Some(result) = self.apply_direct_closure(call_id, callee, arg_refs, expected)
    {
      return result;
    }
    // A pipe reuses this with the left value already inferred; a plain
    // call infers the callee here.
    let segments = self.path_segments(callee);
    let context = self
      .resolve_callee_signature(&segments)
      .map(|(sig, _)| ArgContext::from_signature(&sig, sig.name.clone()));
    let callee_ty = self.infer(callee, None);
    self.apply_function(call_id, callee, &callee_ty, arg_refs, context.as_ref())
  }

  /// Applies a directly applied closure (`(x => …)(lhs)`, which is
  /// also how a pipe segment `lhs |> x => …` and a lifted segment
  /// `lhs |> _.method(…)` lower), when every parameter is
  /// unannotated and every argument is positional: infer the
  /// arguments first and hand their types to the closure as its
  /// expected parameter types, so the body is checked against known
  /// types. Inferring the closure first would leave an unannotated
  /// parameter unconstrained while its body is checked —
  /// `x.map(…)` on a fresh variable then defaults to `Option::map`.
  /// `None` (the caller falls back to the ordinary path) for any
  /// other callee or argument shape.
  fn apply_direct_closure(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> Option<Type> {
    if !arg_refs
      .iter()
      .all(|arg| arg.named.is_none() && !arg.spread)
    {
      return None;
    }
    let Expr::Closure {
      params,
      return_type,
      effects,
      body,
    } = self.body.exprs.get(callee.index()).cloned()?
    else {
      return None;
    };
    if !params.iter().all(|param| param.ty.is_none()) {
      return None;
    }
    let arg_tys: Vec<Type> = arg_refs
      .iter()
      .map(|arg| self.infer(arg.expr, None))
      .collect();
    if params.len() != arg_tys.len() {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {} arguments, found {}",
          params.len(),
          arg_tys.len()
        ),
        IssueAt::Expr(call_id),
      ));
    }
    let ret_ty = expected.cloned().unwrap_or_else(|| self.fresh());
    let expected_fn = Type::function_with_effects(arg_tys, ret_ty, self.fresh_callback_row());
    let callee_ty = self.infer_closure(
      callee,
      &params,
      return_type,
      effects.as_deref(),
      body,
      Some(&expected_fn),
    );
    self.expr_types.insert(callee, callee_ty.clone());
    if let Some(row) = callee_ty.effect_row() {
      self.call_rows.insert(call_id, row.clone());
      self.add_row(&row, call_id);
    }
    Some(match callee_ty.data() {
      TypeData::Function { ret, .. } => (**ret).clone(),
      _ => Type::extern_(),
    })
  }

  /// Instantiates an effect operation's function type: the effect's
  /// generic parameters become fresh variables, its declaration
  /// becomes the row (`Log` for `Log.log`).
  fn operation_type(&mut self, target: &OperationTarget) -> Option<Type> {
    let file = togi_db::package_file(self.db, self.package, target.module.clone())?;
    let decl = effect_decl(self.db, self.package, file, ItemId(target.item));
    let operation = decl
      .operations
      .iter()
      .find(|operation| operation.name == target.operation)?
      .clone();
    self.instantiate_row_vars.clear();
    let map = self.instantiate_params(&decl.owner, &decl.generic_params, &[]);
    let params: Vec<Type> = operation
      .params
      .iter()
      .map(|param| Self::subst_params(&map, param))
      .collect();
    let ret = Self::subst_params(&map, &operation.ret);
    let args: Vec<Type> = decl
      .generic_params
      .iter()
      .enumerate()
      .map(|(index, _)| {
        map
          .get(&(decl.owner.clone(), u32::try_from(index).unwrap_or(u32::MAX)))
          .cloned()
          .unwrap_or_else(Type::unknown)
      })
      .collect();
    let app = EffectApp {
      decl: decl.decl.clone(),
      name: decl.name.clone(),
      args,
    };
    Some(Type::function_with_effects(params, ret, EffectRow {
      effects: vec![app],
      vars: Vec::new(),
    }))
  }

  /// Applies a call performing an effect operation: arguments are
  /// checked against the operation signature and the operation's
  /// effect joins the performed row (unless handled); codegen emits
  /// `fn` operations by evidence passing and `ctl` operations as
  /// generator yields (ADR-0007/0016).
  fn apply_operation(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    target: &OperationTarget,
    arg_refs: &[ArgRef],
  ) -> Type {
    let target = target.clone();
    let origin_file = togi_db::package_file(self.db, self.package, target.module.clone());
    if origin_file.is_some_and(|file| file != self.file) && !target.exported {
      self.issues.push(TypeIssue::new(
        NO_METHOD_CODE,
        format!(
          "`{}` has no operation `{}`",
          target.effect, target.operation
        ),
        IssueAt::Expr(callee),
      ));
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::extern_();
    }
    let Some(fn_ty) = self.operation_type(&target) else {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::extern_();
    };
    self.expr_types.insert(callee, fn_ty.clone());
    self.apply_function(call_id, callee, &fn_ty, arg_refs, None)
  }

  /// Every effect in scope (local and imported) whose declaration is
  /// `decl`, with its file and item, for handler-clause resolution.
  fn effects_for_operation(
    &self,
    operation: &str,
  ) -> Vec<(crate::signatures::EffectDecl, SourceFile, ItemId)> {
    let mut out: Vec<(crate::signatures::EffectDecl, SourceFile, ItemId)> = Vec::new();
    let mut push = |decl: crate::signatures::EffectDecl, file: SourceFile, item: ItemId| {
      if decl
        .operations
        .iter()
        .any(|candidate| candidate.name == operation)
        && !out.iter().any(|(seen, _, _)| seen.decl == decl.decl)
      {
        out.push((decl, file, item));
      }
    };
    for item in &self.tree.items {
      if let Item::Effect(effect_item) = item {
        push(
          effect_decl(self.db, self.package, self.file, effect_item.id),
          self.file,
          effect_item.id,
        );
      }
    }
    let from_path = self.file.path(self.db);
    for item in &self.tree.items {
      let Item::Import(import) = item else {
        continue;
      };
      let Some(source) = import.source.as_deref() else {
        continue;
      };
      let Some(target) = crate::signatures::target_module(self.db, self.package, from_path, source)
      else {
        continue;
      };
      for binding in &import.bindings {
        if binding.kind == togi_hir::ImportBindingKind::Namespace {
          continue;
        }
        let Some((origin_file, origin_name)) = crate::signatures::export_origin(
          self.db,
          self.package,
          target,
          &binding.imported,
          &mut BTreeSet::new(),
        ) else {
          continue;
        };
        let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
        for origin_item in &origin_tree.items {
          if let Item::Effect(effect_item) = origin_item
            && (effect_item.name == origin_name
              || effect_item
                .operations
                .iter()
                .any(|candidate| candidate.name == origin_name))
          {
            push(
              effect_decl(self.db, self.package, origin_file, effect_item.id),
              origin_file,
              effect_item.id,
            );
          }
        }
      }
    }
    out
  }

  /// The declaration origin of a nominal receiver type, when it is a
  /// user `struct`/`enum` (never the core `Option`/`Result`).
  fn nominal_origin(&self, ty: &Type) -> Option<DeclOrigin> {
    let (decl, _) = match ty.data() {
      TypeData::Nominal { decl, args, .. } => (decl.clone(), args.clone()),
      _ => return None,
    };
    if decl.module == "core" {
      return None;
    }
    let file = togi_db::package_file(self.db, self.package, decl.module)?;
    let tree = togi_hir::module_item_tree(self.db, file);
    let origin = local_decl(&tree, file, &decl.name)?;
    (origin.kind != crate::signatures::DeclKind::Alias).then_some(origin)
  }

  /// Whether the nominal type `ty` declares a field (or, for an enum,
  /// a variant field or the tag) named `name`.
  fn has_nominal_field(&mut self, ty: &Type, name: &str) -> bool {
    if self.nominal_field(ty, name).is_some() {
      return true;
    }
    if let Some(record) = self.nominal_as_record(ty)
      && let TypeData::Record { fields, .. } = record.data()
    {
      return fields.iter().any(|(field_name, _)| field_name == name);
    }
    false
  }

  /// The JavaScript name and declaring module of a resolved method.
  fn method_js(&self, method: &MethodDecl) -> (String, String) {
    let type_name = method
      .signature
      .receiver_type_name
      .clone()
      .unwrap_or_default();
    (
      format!("{}${}", type_name, method.signature.name),
      method.file.path(self.db).to_owned(),
    )
  }

  /// Instantiates a method signature into a function type (with the
  /// `self` parameter included): the receiver type's parameters take
  /// the receiver's arguments (fresh variables for a qualified call,
  /// where the first argument binds them), and the method's own
  /// generic parameters take a turbofish's types or fresh variables.
  /// An unannotated private method's return type comes from
  /// [`fn_return_type`] in its declaring module.
  fn instantiate_method(
    &mut self,
    method: &MethodDecl,
    receiver_ty: Option<&Type>,
    given: Option<&[Type]>,
  ) -> Type {
    let sig = method.signature.clone();
    let receiver_args: Vec<Type> =
      receiver_ty.map_or_else(Vec::new, |ty| match self.resolve(ty).data() {
        TypeData::Nominal { args, .. } => args.clone(),
        _ => Vec::new(),
      });
    let mut map: BTreeMap<(String, u32), Type> = BTreeMap::new();
    for index in 0 .. sig.type_generic_params.len() {
      let ty = receiver_args
        .get(index)
        .cloned()
        .unwrap_or_else(|| self.fresh());
      map.insert(
        (
          sig.type_owner.clone(),
          u32::try_from(index).unwrap_or(u32::MAX),
        ),
        ty,
      );
    }
    for index in 0 .. sig.generic_params.len() {
      let ty = given
        .and_then(|given| given.get(index).cloned())
        .unwrap_or_else(|| self.fresh());
      map.insert(
        (sig.owner.clone(), u32::try_from(index).unwrap_or(u32::MAX)),
        ty,
      );
    }
    let params: Vec<Type> = sig
      .params
      .iter()
      .map(|param| {
        param
          .ty
          .as_ref()
          .map_or_else(|| self.fresh(), |ty| Self::subst_params(&map, ty))
      })
      .collect();
    let is_self_call = (method.file, method.item) == (self.file, self.item_id);
    let inferred_ret = if sig.return_type.is_none() && !is_self_call {
      fn_return_type(self.db, self.package, method.file, method.item)
        .filter(|ret| !contains_unknown(ret))
    } else {
      None
    };
    let ret = inferred_ret
      .or_else(|| sig.return_type.clone())
      .map_or_else(|| self.fresh(), |ty| Self::subst_params(&map, &ty));
    self.instantiate_row_vars.clear();
    let row_source = sig.effects.clone().or_else(|| {
      if method.file == self.file
        && let Some(row) = self
          .scc_overrides
          .as_ref()
          .and_then(|overrides| overrides.get(&method.item).cloned())
      {
        Some(row)
      } else if is_self_call {
        None
      } else {
        Some(fn_effect_row(
          self.db,
          self.package,
          method.file,
          method.item,
        ))
      }
    });
    let owners = vec![sig.owner.clone(), sig.type_owner];
    let row = row_source.map_or_else(EffectRow::empty, |declared| {
      self.instantiate_effect_row(&declared, &owners, &map)
    });
    Type::function_with_effects(params, ret, row)
  }

  /// Validates a turbofish on a method call against the method's own
  /// generic parameters, lowering the written types. `None` (with a
  /// diagnostic already issued) on an arity mismatch.
  fn method_given(
    &mut self,
    call_id: ExprId,
    sig: &crate::signatures::FnSignature,
    type_args: &[HirTypeId],
  ) -> Option<Vec<Type>> {
    if type_args.is_empty() {
      return Some(Vec::new());
    }
    if type_args.len() != sig.generic_params.len() {
      let expected = sig.generic_params.len();
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {expected} type argument{}, found {}",
          if expected == 1 { "" } else { "s" },
          type_args.len()
        ),
        IssueAt::Expr(call_id),
      ));
      return None;
    }
    Some(
      type_args
        .iter()
        .map(|id| self.body_type(*id, false, IssueAt::Expr(call_id)))
        .collect(),
    )
  }

  /// Records a settled method call and its callee value for codegen.
  fn record_method(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    method: &MethodDecl,
    receiver: Option<ExprId>,
    arity: usize,
  ) {
    let (js_name, module) = self.method_js(method);
    self.method_calls.insert(call_id, MethodCall {
      js_name: js_name.clone(),
      module: module.clone(),
      has_self: method.signature.has_self,
      receiver,
    });
    self.method_values.insert(callee, MethodValue {
      js_name,
      module,
      receiver,
      arity,
    });
  }

  /// Records only a method value (no call) for codegen.
  fn record_method_value(
    &mut self,
    id: ExprId,
    method: &MethodDecl,
    receiver: Option<ExprId>,
    arity: usize,
  ) {
    let (js_name, module) = self.method_js(method);
    self.method_values.insert(id, MethodValue {
      js_name,
      module,
      receiver,
      arity,
    });
  }

  /// The method `target` names, from its declaring module.
  fn method_decl_of(&self, target: &MethodTarget) -> Option<MethodDecl> {
    let file = togi_db::package_file(self.db, self.package, target.module.clone())?;
    let item = ItemId(target.item);
    Some(MethodDecl {
      file,
      item,
      signature: item_signature(self.db, self.package, file, item),
      exported: target.exported,
    })
  }

  /// Reports `togi/no-method` for a receiver type with an optional
  /// did-you-mean over its visible methods.
  fn no_method(&mut self, callee: ExprId, type_name: &str, name: &str, methods: &[MethodDecl]) {
    let candidates: Vec<String> = methods
      .iter()
      .map(|method| method.signature.name.clone())
      .collect();
    let suggestion = method_suggestion(name, &candidates);
    let suffix = suggestion.map_or_else(String::new, |s| format!("; did you mean `{s}`?"));
    self.issues.push(TypeIssue::new(
      NO_METHOD_CODE,
      format!("`{type_name}` has no method `{name}`{suffix}"),
      IssueAt::Expr(callee),
    ));
  }

  /// Applies a dot call to a method when the receiver's nominal type
  /// declares one. `None` when the receiver is no user nominal type
  /// (records, `Extern`, collections and core types keep their
  /// existing member-call paths) or when a field of that name exists
  /// (the field keeps the call — see `member_result`). A nominal
  /// receiver with neither is `togi/no-method`.
  #[allow(
    clippy::too_many_arguments,
    reason = "a call-site bundle mirroring apply_intrinsic"
  )]
  fn apply_method_member(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    object: ExprId,
    name: &str,
    object_ty: &Type,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
  ) -> Option<Type> {
    let pruned = self.resolve(object_ty);
    let origin = self.nominal_origin(&pruned)?;
    let methods = visible_methods_of_decl(self.db, self.package, origin, self.file);
    let Some(method) = methods.iter().find(|m| m.signature.name == name) else {
      if self.has_nominal_field(&pruned, name) {
        return None;
      }
      let type_name = decl_key_of(self.db, origin).name;
      self.no_method(callee, &type_name, name, &methods);
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Some(Type::extern_());
    };
    let method = method.clone();
    let Some(given) = self.method_given(call_id, &method.signature, type_args) else {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Some(Type::extern_());
    };
    let fn_ty = self.instantiate_method(&method, Some(object_ty), Some(&given));
    let TypeData::Function {
      params,
      ret,
      effects: row,
    } = fn_ty.data().clone()
    else {
      return Some(Type::extern_());
    };
    let explicit: &[Type] = if method.signature.has_self && !params.is_empty() {
      &params[1 ..]
    } else {
      &params
    };
    self.record_method(call_id, callee, &method, Some(object), explicit.len());
    let dropped = Type::function_with_effects(explicit.to_vec(), (*ret).clone(), row.clone());
    self.expr_types.insert(callee, dropped);
    let has_spread = arg_refs.iter().any(|arg| arg.spread);
    if !has_spread && explicit.len() != arg_refs.len() {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {} arguments, found {}",
          explicit.len(),
          arg_refs.len()
        ),
        IssueAt::Expr(call_id),
      ));
    }
    let type_name = decl_key_of(self.db, origin).name;
    let context = ArgContext::from_signature(&method.signature, format!("{type_name}::{name}"));
    for (index, arg) in arg_refs.iter().enumerate() {
      if arg.spread {
        let _ = self.infer(arg.expr, None);
      } else if let Some(expected) = explicit.get(index) {
        let expected = expected.clone();
        let before = self.issues.len();
        self.infer(arg.expr, Some(&expected));
        if let Some(param) = context.params.get(index) {
          for issue in &mut self.issues[before ..] {
            if issue.at == IssueAt::Expr(arg.expr)
              && issue.code == TYPE_MISMATCH_CODE
              && issue.message.starts_with("expected ")
            {
              issue.message = format!(
                "{} (parameter `{param}` of `{}`)",
                issue.message, context.callee
              );
            }
          }
        }
      } else {
        let _ = self.infer(arg.expr, None);
      }
    }
    self.add_row(&row, call_id);
    self.call_rows.insert(call_id, row);
    Some((*ret).clone())
  }

  /// Applies a qualified call (`Type::name(…)`) to the method
  /// resolution classified the callee path as.
  /// The nominal type of the declaration `module`/`name`, with one
  /// fresh inference variable per generic parameter (for derived
  /// signatures): a use like `Box::encode(b)` with `b: Box<Int>`
  /// instantiates the derived function's `T` from its argument
  /// instead of demanding the rigid parameter `Box<T>`.
  fn nominal_of_decl(&mut self, module: &str, name: &str) -> Type {
    let mut args = Vec::new();
    if let Some(file) = togi_db::package_file(self.db, self.package, module.to_owned()) {
      let tree = togi_hir::module_item_tree(self.db, file);
      for item in &tree.items {
        let generics = match item {
          togi_hir::Item::Struct(item) if item.name == name => Some(&item.generic_params),
          togi_hir::Item::Enum(item) if item.name == name => Some(&item.generic_params),
          _ => None,
        };
        if let Some(generics) = generics {
          args = generics.iter().map(|_| self.fresh()).collect();
          break;
        }
      }
    }
    Type::nominal(DeclKey::new(module.to_owned(), name.to_owned()), args)
  }

  /// Whether the declaration `decl` derives `Eq` (ADR-0009).
  fn nominal_derives_eq(&self, decl: &DeclKey) -> bool {
    let Some(file) = togi_db::package_file(self.db, self.package, decl.module.clone()) else {
      return false;
    };
    let tree = togi_hir::module_item_tree(self.db, file);
    tree.items.iter().any(|item| match item {
      togi_hir::Item::Struct(item) => item.name == decl.name && item.derives.eq,
      togi_hir::Item::Enum(item) => item.name == decl.name && item.derives.eq,
      _ => false,
    })
  }

  /// The function type of a derived associated function (ADR-0009):
  /// `encode: fn(Type) -> Unknown`, `decode: fn(Unknown) ->
  /// Result<Type, String>`, `inspect: fn(Type) -> String`, all pure.
  /// A cross-module use of an unexported type's derived function is
  /// `togi/no-method`, like an unexported method.
  fn derived_fn_type(&mut self, target: &togi_hir::DerivedTarget, at: ExprId) -> Type {
    let origin = togi_db::package_file(self.db, self.package, target.module.clone());
    if origin.is_some_and(|file| file != self.file) && !target.exported {
      self.issues.push(TypeIssue::new(
        NO_METHOD_CODE,
        format!(
          "`{}` has no derived `{}`",
          target.type_name,
          target.kind.name()
        ),
        IssueAt::Expr(at),
      ));
      return Type::function(vec![Type::unknown()], Type::extern_());
    }
    let nominal = self.nominal_of_decl(&target.module, &target.type_name);
    match target.kind {
      togi_hir::DerivedKind::Encode => Type::function(vec![nominal], Type::unknown()),
      togi_hir::DerivedKind::Decode =>
        Type::function(vec![Type::unknown()], Type::result(nominal, Type::string())),
      togi_hir::DerivedKind::Inspect => Type::function(vec![nominal], Type::string()),
    }
  }

  /// Applies a derived associated-function call (`Type::encode(…)`).
  fn apply_derived(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    target: &togi_hir::DerivedTarget,
    arg_refs: &[ArgRef],
  ) -> Type {
    let target = target.clone();
    let fn_ty = self.derived_fn_type(&target, callee);
    self.expr_types.insert(callee, fn_ty.clone());
    self.apply_function(call_id, callee, &fn_ty, arg_refs, None)
  }

  /// Applies an `inspect(value, expected)` call (ADR-0032):
  /// `inspect<T>(value: T, expected: String) -> ()`, pure.
  fn apply_inspect(&mut self, call_id: ExprId, callee: ExprId, arg_refs: &[ArgRef]) -> Type {
    let fn_ty = Type::function(vec![self.fresh(), Type::string()], Type::unit());
    self.expr_types.insert(callee, fn_ty.clone());
    self.apply_function(call_id, callee, &fn_ty, arg_refs, None)
  }

  /// Applies the built-in `decode::<T>(raw) -> Result<T, String>`
  /// (ADR-0009): `T` is pinned by the single turbofish type argument
  /// and validated with the derived codecs' shape rules, so an inline
  /// decode of an `Extern`/function/`Map<Int, _>` shape is diagnosed
  /// exactly like a derived field of that shape would be. The raw
  /// argument is checked against `Unknown` (an `Extern` from
  /// `JSON.parse(…)` passes the boundary hole). The pinned `T` is
  /// recorded for codegen, which reuses its codec generator. `None`
  /// (the ordinary call paths apply) when there is no turbofish, the
  /// callee is not the bare name `decode`, or a local, module-level or
  /// imported `decode` shadows the built-in.
  fn apply_decode_builtin(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
  ) -> Option<Type> {
    if type_args.is_empty() || self.path_segments(callee).as_slice() != ["decode"] {
      return None;
    }
    if self.scopes.iter().any(|scope| scope.contains_key("decode"))
      || self.tree.items.iter().any(
        |item| matches!(item, Item::Function(item) if item.name == "decode" && !item.is_method()),
      )
      || self.imported_signature("decode").is_some()
    {
      return None;
    }
    if type_args.len() != 1 {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!("expected 1 type argument, found {}", type_args.len()),
        IssueAt::Expr(call_id),
      ));
      self.decode_calls.insert(call_id, Type::unknown());
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Some(Type::result(Type::unknown(), Type::string()));
    }
    let ty = self.body_type(type_args[0], false, IssueAt::Expr(call_id));
    let mut messages = Vec::new();
    validate_codec_ty(
      self.db,
      self.package,
      &ty,
      "Decode",
      &format!("decode::<{ty}>"),
      0,
      &mut messages,
    );
    messages.sort();
    messages.dedup();
    for message in messages {
      self.issues.push(TypeIssue::new(
        UNSUPPORTED_DERIVE_CODE,
        message,
        IssueAt::Expr(call_id),
      ));
    }
    self.decode_calls.insert(call_id, ty.clone());
    let fn_ty = Type::function(vec![Type::unknown()], Type::result(ty, Type::string()));
    self.expr_types.insert(callee, fn_ty.clone());
    Some(self.apply_function(call_id, callee, &fn_ty, arg_refs, None))
  }

  fn apply_method_path(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    target: &MethodTarget,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
  ) -> Type {
    let Some(method) = self.method_decl_of(target) else {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::extern_();
    };
    if method.file != self.file && !target.exported {
      self.issues.push(TypeIssue::new(
        NO_METHOD_CODE,
        format!("`{}` has no method `{}`", target.type_name, target.method),
        IssueAt::Expr(callee),
      ));
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::extern_();
    }
    let Some(given) = self.method_given(call_id, &method.signature, type_args) else {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::extern_();
    };
    let fn_ty = self.instantiate_method(&method, None, Some(&given));
    let arity = match fn_ty.data() {
      TypeData::Function { params, .. } => params
        .len()
        .saturating_sub(usize::from(method.signature.has_self)),
      _ => 0,
    };
    self.record_method(call_id, callee, &method, None, arity);
    self.expr_types.insert(callee, fn_ty.clone());
    let context = ArgContext::from_signature(
      &method.signature,
      format!("{}::{}", target.type_name, target.method),
    );
    self.apply_function(call_id, callee, &fn_ty, arg_refs, Some(&context))
  }

  /// The type of a member used as a value naming a method (no field
  /// of that name — fields win for access): the method's function
  /// type without `self`.
  fn member_method_value(
    &mut self,
    id: ExprId,
    object: ExprId,
    object_ty: &Type,
    name: &str,
  ) -> Option<Type> {
    let pruned = self.resolve(object_ty);
    let origin = self.nominal_origin(&pruned)?;
    if self.has_nominal_field(&pruned, name) {
      return None;
    }
    let methods = visible_methods_of_decl(self.db, self.package, origin, self.file);
    let method = methods.iter().find(|m| m.signature.name == name)?.clone();
    let fn_ty = self.instantiate_method(&method, Some(object_ty), None);
    let TypeData::Function {
      params,
      ret,
      effects: row,
    } = fn_ty.data().clone()
    else {
      return Some(Type::extern_());
    };
    let explicit: Vec<Type> = if method.signature.has_self && !params.is_empty() {
      params[1 ..].to_vec()
    } else {
      params
    };
    let arity = explicit.len();
    self.record_method_value(id, &method, Some(object), arity);
    Some(Type::function_with_effects(explicit, (*ret).clone(), row))
  }

  /// Applies a built-in collection member's function type: arguments
  /// are checked positionally when a parameter type is known, extra
  /// arguments are inferred unchecked, and missing trailing
  /// (optional in JavaScript) arguments are not an error.
  fn apply_builtin_member(&mut self, call_id: ExprId, fn_ty: &Type, arg_refs: &[ArgRef]) -> Type {
    let TypeData::Function { params, ret, .. } = self.resolve(fn_ty).data().clone() else {
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Type::extern_();
    };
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
    // A callback handed to a built-in is invoked by it, so the
    // callback's own row is performed here (effect-polymorphic
    // `map`/`filter`/…, ADR-0007). The built-in itself is pure.
    for (index, arg) in arg_refs.iter().enumerate() {
      if arg.spread {
        continue;
      }
      if let Some(param) = params.get(index) {
        let param = self.resolve(param);
        if let TypeData::Function { effects, .. } = param.data() {
          let row = effects.clone();
          self.add_row(&row, call_id);
        }
      }
    }
    self.call_rows.insert(call_id, EffectRow::empty());
    (*ret).clone()
  }

  /// Infers one argument of an intrinsic method call against its
  /// expected type; a missing or spread argument infers unchecked.
  fn intrinsic_arg(&mut self, args: &[ArgRef], index: usize, expected: Option<&Type>) -> Type {
    match args.get(index) {
      Some(arg) if !arg.spread => self.infer(arg.expr, expected),
      Some(arg) => self.infer(arg.expr, None),
      None => expected.cloned().unwrap_or_else(|| self.fresh()),
    }
  }

  /// The payload type an expected `Option`/`Result` would pin for
  /// a method whose result is an `Option`/`Result` (the `U` in
  /// `map`/`andThen`), when the call site wrote one.
  fn expected_inner(&self, expected: Option<&Type>, is_result: bool) -> Option<Type> {
    let expected = self.resolve(expected?);
    if is_result {
      expected.result_args().map(|(ok, _)| ok)
    } else {
      expected.option_inner()
    }
  }

  /// Types a call to an `Option`/`Result` intrinsic method
  /// (ADR-0024 names, the spec's list): the receiver's type picks
  /// the method table, `Option<T>` methods are separate from
  /// `Result<T, E>` ones, and the call is recorded for codegen's
  /// inline emission. `None` when the name is no intrinsic, when
  /// `map` belongs to a collection receiver, or when the receiver
  /// is `Extern`/`Unknown` (the interim hole: an ordinary member
  /// call, unchecked). A variable receiver binds to the table the
  /// method name (or an expected `Option`/`Result` result) calls
  /// for; an ambiguous method defaults to `Option`, as `?` does.
  #[allow(
    clippy::too_many_lines,
    reason = "receiver classification plus the two method tables' shared framing"
  )]
  fn apply_intrinsic(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    name: &str,
    object_ty: &Type,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> Option<Type> {
    const ZERO_ARG: [&str; 7] = ["isSome", "isNone", "isOk", "isErr", "ok", "err", "unwrap"];
    let is_intrinsic = matches!(
      name,
      "unwrapOr"
        | "unwrapOrElse"
        | "expect"
        | "map"
        | "andThen"
        | "orElse"
        | "okOr"
        | "mapErr"
        | "ok"
        | "err"
    ) || ZERO_ARG.contains(&name);
    if !is_intrinsic {
      return None;
    }
    let pruned = self.resolve(object_ty);
    let result_only = matches!(name, "isOk" | "isErr" | "ok" | "err" | "mapErr");
    let option_only = matches!(name, "isSome" | "isNone" | "okOr");
    let (is_result, ok_ty, err_ty): (bool, Type, Option<Type>) =
      if let Some(inner) = pruned.option_inner() {
        (false, inner, None)
      } else if let Some((ok, err)) = pruned.result_args() {
        (true, ok, Some(err))
      } else if matches!(pruned.data(), TypeData::Extern | TypeData::Unknown)
        || name == "map" && !matches!(pruned.data(), TypeData::Var(_))
      {
        // The opaque hole, and `map` on a collection receiver
        // (an ordinary JavaScript call, handled by the caller).
        return None;
      } else if let TypeData::Var(id) = pruned.data() {
        let id = *id;
        let from_expected = !result_only
          && matches!(name, "map" | "andThen" | "orElse")
          && expected.is_some_and(|ty| self.resolve(ty).result_args().is_some());
        let ok = self.fresh();
        if result_only || from_expected {
          let err = self.fresh();
          let _ = self.bind_var(id, &Type::result(ok.clone(), err.clone()));
          (true, ok, Some(err))
        } else {
          let _ = self.bind_var(id, &Type::option(ok.clone()));
          (false, ok, None)
        }
      } else {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!(
            "`{name}` is an Option/Result method, found {}",
            pruned.print_abbreviated()
          ),
          IssueAt::Expr(callee),
        ));
        for arg in arg_refs {
          let _ = self.infer(arg.expr, None);
        }
        return Some(Type::extern_());
      };
    self.intrinsic_calls.insert(call_id, IntrinsicCall {
      method: name.to_owned(),
      is_result,
    });
    if (option_only && is_result) || (result_only && !is_result) {
      let (owner, other) = if is_result {
        ("Result", "an Option")
      } else {
        ("Option", "a Result")
      };
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!("`{name}` is a {owner} method, not {other} value"),
        IssueAt::Expr(callee),
      ));
      for arg in arg_refs {
        let _ = self.infer(arg.expr, None);
      }
      return Some(Type::extern_());
    }
    let arity = usize::from(!ZERO_ARG.contains(&name));
    if arg_refs.len() != arity {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!("expected {arity} arguments, found {}", arg_refs.len()),
        IssueAt::Expr(call_id),
      ));
    }
    let (param, ret) = if is_result {
      let err = err_ty.unwrap_or_else(Type::unknown);
      self.result_intrinsic(name, &ok_ty, &err, arg_refs, expected)
    } else {
      self.option_intrinsic(name, &ok_ty, arg_refs, expected)
    };
    // The intrinsic itself is pure (spec), but a callback it invokes
    // performs its own effects here.
    if let Some(param_ty) = &param
      && let Some(row) = self.resolve(param_ty).effect_row()
    {
      self.add_row(&row, call_id);
    }
    let params = param.map_or_else(Vec::new, |param| vec![param]);
    self
      .expr_types
      .insert(callee, Type::function(params, ret.clone()));
    Some(ret)
  }

  /// A fresh row variable row for an effect-polymorphic callback.
  fn fresh_callback_row(&mut self) -> EffectRow {
    EffectRow {
      effects: Vec::new(),
      vars: vec![EffectVar::Var(self.fresh_row_var())],
    }
  }

  /// An intrinsic callback type: effect-polymorphic (a fresh row
  /// variable), like the built-in collection callbacks.
  fn callback_type(&mut self, params: Vec<Type>, ret: Type) -> Type {
    let row = self.fresh_callback_row();
    Type::function_with_effects(params, ret, row)
  }

  /// The `Option<T>` intrinsic method tables: each arm infers the
  /// (at most one) argument against the type the method dictates
  /// and returns the argument type and the result type.
  fn option_intrinsic(
    &mut self,
    name: &str,
    ok_ty: &Type,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> (Option<Type>, Type) {
    match name {
      "unwrapOr" => {
        self.intrinsic_arg(arg_refs, 0, Some(ok_ty));
        (Some(ok_ty.clone()), ok_ty.clone())
      },
      "unwrapOrElse" => {
        let fn_ty = self.callback_type(Vec::new(), ok_ty.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), ok_ty.clone())
      },
      "map" => {
        let out = self
          .expected_inner(expected, false)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(vec![ok_ty.clone()], out.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::option(out))
      },
      "andThen" => {
        let out = self
          .expected_inner(expected, false)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(vec![ok_ty.clone()], Type::option(out.clone()));
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::option(out))
      },
      "orElse" => {
        let fn_ty = self.callback_type(Vec::new(), Type::option(ok_ty.clone()));
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::option(ok_ty.clone()))
      },
      "expect" => {
        let message = Type::string();
        self.intrinsic_arg(arg_refs, 0, Some(&message));
        (Some(message), ok_ty.clone())
      },
      "okOr" => {
        let err = match expected {
          Some(ty) => self
            .resolve(ty)
            .result_args()
            .map_or_else(|| self.fresh(), |(_, err)| err),
          None => self.fresh(),
        };
        self.intrinsic_arg(arg_refs, 0, Some(&err));
        (Some(err.clone()), Type::result(ok_ty.clone(), err))
      },
      "isSome" | "isNone" => (None, Type::bool_()),
      _ => (None, ok_ty.clone()),
    }
  }

  /// The `Result<T, E>` intrinsic method tables: `map` transforms
  /// the `Ok` value, `mapErr` the error, `ok`/`err` project to
  /// `Option`, and the rest mirror `Option`'s payload rules.
  fn result_intrinsic(
    &mut self,
    name: &str,
    ok_ty: &Type,
    err_ty: &Type,
    arg_refs: &[ArgRef],
    expected: Option<&Type>,
  ) -> (Option<Type>, Type) {
    match name {
      "unwrapOr" => {
        self.intrinsic_arg(arg_refs, 0, Some(ok_ty));
        (Some(ok_ty.clone()), ok_ty.clone())
      },
      "unwrapOrElse" => {
        let fn_ty = self.callback_type(vec![err_ty.clone()], ok_ty.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), ok_ty.clone())
      },
      "map" => {
        let out = self
          .expected_inner(expected, true)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(vec![ok_ty.clone()], out.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(out, err_ty.clone()))
      },
      "mapErr" => {
        let out = expected
          .and_then(|ty| self.resolve(ty).result_args())
          .map_or_else(|| self.fresh(), |(_, err)| err);
        let fn_ty = self.callback_type(vec![err_ty.clone()], out.clone());
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(ok_ty.clone(), out))
      },
      "andThen" => {
        let out = self
          .expected_inner(expected, true)
          .unwrap_or_else(|| self.fresh());
        let fn_ty = self.callback_type(
          vec![ok_ty.clone()],
          Type::result(out.clone(), err_ty.clone()),
        );
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(out, err_ty.clone()))
      },
      "orElse" => {
        let out = expected
          .and_then(|ty| self.resolve(ty).result_args())
          .map_or_else(|| self.fresh(), |(_, err)| err);
        let fn_ty = self.callback_type(
          vec![err_ty.clone()],
          Type::result(ok_ty.clone(), out.clone()),
        );
        self.intrinsic_arg(arg_refs, 0, Some(&fn_ty));
        (Some(fn_ty), Type::result(ok_ty.clone(), out))
      },
      "expect" => {
        let message = Type::string();
        self.intrinsic_arg(arg_refs, 0, Some(&message));
        (Some(message), ok_ty.clone())
      },
      "ok" => (None, Type::option(ok_ty.clone())),
      "err" => (None, Type::option(err_ty.clone())),
      "isOk" | "isErr" => (None, Type::bool_()),
      _ => (None, ok_ty.clone()),
    }
  }

  /// Resolves a turbofish call (`id::<String>(…)`) to its function's
  /// signature with the written type arguments pinned. `None` when the
  /// callee is no plain (local or imported) function — the generic
  /// path then applies (methods on nominal types arrive in ticket 05).
  fn apply_turbofish(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
  ) -> Option<Type> {
    let segments = self.path_segments(callee);
    let (sig, origin_item) = self.resolve_callee_signature(&segments)?;
    if type_args.len() != sig.generic_params.len() {
      let expected = sig.generic_params.len();
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {expected} type argument{}, found {}",
          if expected == 1 { "" } else { "s" },
          type_args.len()
        ),
        IssueAt::Expr(call_id),
      ));
      return None;
    }
    let given: Vec<Type> = type_args
      .iter()
      .map(|id| self.body_type(*id, false, IssueAt::Expr(call_id)))
      .collect();
    let inferred_ret = origin_item.and_then(|(origin_file, item)| {
      if sig.return_type.is_some() {
        None
      } else {
        fn_return_type(self.db, self.package, origin_file, item)
          .filter(|ret| !contains_unknown(ret))
      }
    });
    let row = origin_item.and_then(|(origin_file, item)| {
      if sig.effects.is_some() {
        None
      } else {
        Some(fn_effect_row(self.db, self.package, origin_file, item))
      }
    });
    let fn_ty = self.instantiate_signature(&sig, inferred_ret.as_ref(), row.as_ref(), Some(&given));
    self.expr_types.insert(callee, fn_ty.clone());
    let context = ArgContext::from_signature(&sig, sig.name.clone());
    Some(self.apply_function(call_id, callee, &fn_ty, arg_refs, Some(&context)))
  }

  /// The signature a plain callee path names: a same-module function
  /// (with its item, for inferred returns), an imported function, or a
  /// namespace-qualified imported function. A locally bound name
  /// shadows all of these and resolves to `None`.
  fn resolve_callee_signature(
    &self,
    segments: &[String],
  ) -> Option<(crate::signatures::FnSignature, Option<(SourceFile, ItemId)>)> {
    let first = segments.first()?;
    if self.scopes.iter().any(|scope| scope.contains_key(first)) {
      return None;
    }
    match segments {
      [name] => {
        for item in &self.tree.items {
          if let Item::Function(fn_item) = item
            && fn_item.name == *name
            && !fn_item.is_method()
          {
            let sig = item_signature(self.db, self.package, self.file, fn_item.id);
            return Some((sig, Some((self.file, fn_item.id))));
          }
        }
        self.imported_signature(name)
      },
      [namespace, exported] => {
        let module = crate::signatures::namespace_module(
          self.db,
          self.package,
          &self.tree,
          self.file,
          namespace,
        )?;
        let (origin_file, origin_name) = crate::signatures::export_origin(
          self.db,
          self.package,
          module,
          exported,
          &mut BTreeSet::new(),
        )?;
        let origin_tree = togi_hir::module_item_tree(self.db, origin_file);
        for item in &origin_tree.items {
          if let Item::Function(fn_item) = item
            && fn_item.name == origin_name
            && !fn_item.is_method()
          {
            let sig = item_signature(self.db, self.package, origin_file, fn_item.id);
            return Some((sig, Some((origin_file, fn_item.id))));
          }
        }
        None
      },
      _ => None,
    }
  }

  fn apply_function(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    callee_ty: &Type,
    arg_refs: &[ArgRef],
    context: Option<&ArgContext>,
  ) -> Type {
    let pruned = self.resolve(callee_ty);
    match pruned.data().clone() {
      TypeData::Function {
        params,
        ret,
        effects: row,
      } => {
        self.call_rows.insert(call_id, row.clone());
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
            let before = self.issues.len();
            let found = self.infer(arg.expr, Some(&expected));
            self.capture_argument_mismatch(arg.expr, &expected, &found);
            // Label a mismatch at this argument with the parameter
            // it was checked against, when the callee's signature
            // names it: "expected String, found Int (parameter
            // `name` of `greet`)".
            if let Some(context) = context
              && let Some(param) = context.params.get(index)
            {
              for issue in &mut self.issues[before ..] {
                if issue.at == IssueAt::Expr(arg.expr)
                  && issue.code == TYPE_MISMATCH_CODE
                  && issue.message.starts_with("expected ")
                {
                  issue.message = format!(
                    "{} (parameter `{param}` of `{}`)",
                    issue.message, context.callee
                  );
                }
              }
            }
          } else {
            let _ = self.infer(arg.expr, None);
          }
        }
        // The callee's row is performed by the call (after argument
        // checking, so row variables the arguments pinned are read
        // in their bound form).
        self.add_row(&row, call_id);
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
        // Every call on an `Extern` value performs `Js`, except the
        // pure built-in list (one table: `is_pure_extern_callee`).
        if pruned.is_extern() && !is_pure_extern_callee(&self.path_segments(callee)) {
          self.add_effect(native_js_app(), call_id);
        }
        self.call_rows.insert(call_id, EffectRow::empty());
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

  /// Reports a synthetic `_` capture (`$capture => …`) passed where a
  /// non-function is expected: the capture lifted the innermost call
  /// argument, so it can never satisfy this parameter — and a
  /// closure's expected-type check is otherwise skipped, leaving
  /// only a confusing downstream mismatch. Names the trap and the
  /// two spellings that mean what the writer most likely meant.
  fn capture_argument_mismatch(&mut self, arg: ExprId, expected: &Type, found: &Type) {
    let is_capture = matches!(
      self.body.exprs.get(arg.index()),
      Some(Expr::Closure { params, .. })
        if params.len() == 1 && params[0].name == "$capture" && params[0].ty.is_none()
    );
    if !is_capture {
      return;
    }
    let expected_pruned = self.resolve(expected);
    let found_pruned = self.resolve(found);
    let expected_is_function = matches!(
      expected_pruned.data(),
      TypeData::Function { .. } | TypeData::Var(_) | TypeData::Extern | TypeData::Unknown
    );
    if !expected_is_function && matches!(found_pruned.data(), TypeData::Function { .. }) {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected {}, found {} from a `_` capture; a `_` lifts \
           only the innermost call argument, so this capture is \
           the argument to the inner call, not the outer one — \
           write an explicit arrow `x => f(..., x.field)` or \
           compose it with the outer call as `_.field >> f(..., _)`",
          expected_pruned.print_abbreviated(),
          found_pruned.print_abbreviated(),
        ),
        IssueAt::Expr(arg),
      ));
    }
  }

  fn constructor_call(
    &mut self,
    call_id: ExprId,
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
        self.constructor_nominal_call(call_id, target, segments, args, expected),
    }
  }

  /// Checks a constructor call's arguments against its fields:
  /// infers each argument against its field's type, reports a named
  /// argument naming no field, and reports fields no argument
  /// provides at the whole call.
  fn check_constructor_args(
    &mut self,
    call_id: ExprId,
    target: &ConstructorTarget,
    is_variant: bool,
    fields: &[FieldSig],
    args: &[ArgRef],
  ) {
    // Every field named (multi-field constructors take named
    // arguments only, ADR-0021): a named argument naming no field
    // is `togi/no-field` (not a positional fill), and a field no
    // argument provides is missing-field, reported at the whole
    // call. A spread supplies the rest, so it silences both.
    let all_named = !fields.is_empty() && fields.iter().all(|field| field.name.is_some());
    let field_names: Vec<String> = fields
      .iter()
      .filter_map(|field| field.name.clone())
      .collect();
    let display = if is_variant && !target.enum_name.is_empty() {
      format!("{}::{}", target.enum_name, target.name)
    } else {
      target.name.clone()
    };
    let mut provided: BTreeSet<String> = BTreeSet::new();
    let mut has_spread = false;
    let mut positional = 0_usize;
    for arg in args {
      if arg.spread {
        has_spread = true;
        let _ = self.infer(arg.expr, None);
        continue;
      }
      if let Some(key) = &arg.named {
        if all_named && !field_names.contains(key) {
          let suggestion = method_suggestion(key, &field_names);
          let suffix = suggestion.map_or_else(String::new, |s| format!("; did you mean `{s}`?"));
          let listing = field_names
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
          self.issues.push(TypeIssue::new(
            NO_FIELD_CODE,
            format!("`{display}` has no field `{key}`{suffix}; its fields are {listing}"),
            IssueAt::Expr(arg.expr),
          ));
          let _ = self.infer(arg.expr, None);
          continue;
        }
        if !all_named && fields.len() == 1 && !field_names.contains(key) {
          // A single unnamed field has no name to give an argument
          // (`Parse(error: …)`): it takes one positional argument.
          self.issues.push(TypeIssue::new(
            NO_FIELD_CODE,
            format!(
              "`{display}` has no named field `{key}`; its single field is unnamed and takes a positional argument: `{display}(…)`"
            ),
            IssueAt::Expr(arg.expr),
          ));
          let _ = self.infer(arg.expr, None);
          continue;
        }
        if field_names.contains(key) {
          provided.insert(key.clone());
        }
        let field_ty = self.constructor_field_type(fields, positional, arg);
        match field_ty {
          Some(field_ty) => {
            self.infer(arg.expr, Some(&field_ty));
          },
          None => {
            let _ = self.infer(arg.expr, None);
          },
        }
        continue;
      }
      // Punning: a bare field-named argument on a multi-field
      // constructor provides that field.
      let punned = (fields.len() > 1)
        .then(|| match self.body.exprs.get(arg.expr.index()) {
          Some(Expr::Name(name)) if field_names.contains(name) => Some(name.clone()),
          _ => None,
        })
        .flatten();
      // A positional argument fills the next field no earlier
      // argument provided (its unnamed/named form is resolution's
      // diagnostic to give; typing it against that field avoids a
      // cascade here).
      let slot = if punned.is_some() || !all_named {
        positional
      } else {
        fields
          .iter()
          .enumerate()
          .find(|(_, field)| {
            field
              .name
              .as_ref()
              .is_some_and(|name| !provided.contains(name))
          })
          .map_or(positional, |(index, _)| index)
      };
      if let Some(name) = &punned {
        provided.insert(name.clone());
      } else if let Some(name) = fields.get(slot).and_then(|field| field.name.clone()) {
        provided.insert(name);
      }
      let field_ty = self.constructor_field_type(fields, slot, arg);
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
    if all_named && !has_spread {
      self.report_missing_fields(call_id, &display, &field_names, &provided);
    }
  }

  /// Reports `togi/no-field` at a constructor call for every field
  /// no argument provided, spelling the full construction.
  fn report_missing_fields(
    &mut self,
    call_id: ExprId,
    display: &str,
    field_names: &[String],
    provided: &BTreeSet<String>,
  ) {
    let missing: Vec<String> = field_names
      .iter()
      .filter(|name| !provided.contains(*name))
      .cloned()
      .collect();
    if missing.is_empty() {
      return;
    }
    let listing = missing
      .iter()
      .map(|name| format!("`{name}`"))
      .collect::<Vec<_>>()
      .join(", ");
    let spelling = field_names
      .iter()
      .map(|name| format!("{name}: …"))
      .collect::<Vec<_>>()
      .join(", ");
    let plural = if missing.len() == 1 {
      "field"
    } else {
      "fields"
    };
    self.issues.push(TypeIssue::new(
      NO_FIELD_CODE,
      format!(
        "`{display}` is missing {plural} {listing}; construct it with `{display} {{ {spelling} }}`"
      ),
      IssueAt::Expr(call_id),
    ));
  }

  fn constructor_nominal_call(
    &mut self,
    call_id: ExprId,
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
    self.check_constructor_args(call_id, target, is_variant, &fields, args);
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
    expected: Option<&Type>,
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
        // An expected function type whose return is this declaration
        // pins the declaration's generic arguments (`xs.map(UserId)`).
        let expected_args: Vec<Type> = expected
          .and_then(|ty| match self.resolve(ty).data() {
            TypeData::Function { ret, .. } => match ret.data() {
              TypeData::Nominal {
                decl: ret_decl,
                args,
                ..
              } if *ret_decl == decl => Some(args.clone()),
              _ => None,
            },
            _ => None,
          })
          .unwrap_or_default();
        let (fields, map) = self.constructor_fields(origin, variant_name, &expected_args);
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

  fn infer_new(
    &mut self,
    id: ExprId,
    callee: ExprId,
    args: &[ExprId],
    expected: Option<&Type>,
  ) -> Type {
    let callee_ty = self.infer(callee, None);
    let mut arg_tys = Vec::new();
    for arg in args {
      arg_tys.push(self.infer(*arg, None));
    }
    // `new Map()` / `new Set()` with no arguments are the native
    // collections, typed from the expected type where one pins the
    // type arguments (and fresh elsewhere, pinned by later uses).
    // With one argument they are typed from it (ADR-0024): `new
    // Set(arr)` for `arr: Array<T>` is `Set<T>`, `new Map(entries)`
    // for `entries: Array<(K, V)>` is `Map<K, V>` (a `Set`/`Map`
    // argument already has the collection type).
    let global_collection = match self.body.exprs.get(callee.index()).cloned() {
      Some(Expr::Name(name)) if name == "Map" || name == "Set" => Some(name),
      _ => None,
    }
    // A togi binding called `Map`/`Set` shadows the global (its
    // inferred type is then not the JS-global `Extern` hole).
    .filter(|_| {
      self.resolve(&callee_ty).is_extern()
        && !matches!(
          self.resolved_exprs.get(&callee),
          Some(ResolvedExpr::Constructor(_) | ResolvedExpr::Method(_))
        )
    });
    if let Some(name) = &global_collection
      && args.len() == 1
      && let Some(arg_ty) = arg_tys.first()
    {
      let resolved = self.resolve(arg_ty);
      let candidate = match (name.as_str(), resolved.data().clone()) {
        ("Set", TypeData::Array(elem)) => Some(Type::set((*elem).clone())),
        ("Set", TypeData::Set(_)) | ("Map", TypeData::Map(_, _)) => Some(resolved.clone()),
        ("Map", TypeData::Array(elem)) => match (*elem).data().clone() {
          TypeData::Tuple(mut elems) if elems.len() == 2 => {
            let value = elems.pop().unwrap_or_else(Type::unknown);
            let key = elems.pop().unwrap_or_else(Type::unknown);
            Some(Type::map(key, value))
          },
          // JavaScript entries are two-element arrays (`[['a', 1]]`):
          // the element type is an array, not a tuple, so the key and
          // value types stay fresh for later uses to pin.
          TypeData::Array(_) => Some(Type::map(self.fresh(), self.fresh())),
          _ => None,
        },
        _ => None,
      };
      if let Some(candidate) = candidate {
        if let Some(expected_ty) = expected
          && !self.assignable(expected_ty, &candidate)
        {
          self.mismatch(IssueAt::Expr(id), expected_ty, &candidate);
        }
        return candidate;
      }
    }
    if args.is_empty()
      && let Some(name) = &global_collection
    {
      let expected_args = expected.and_then(|ty| match self.resolve(ty).data().clone() {
        TypeData::Map(key, value) if name == "Map" => Some(vec![(*key).clone(), (*value).clone()]),
        TypeData::Set(elem) if name == "Set" => Some(vec![(*elem).clone()]),
        _ => None,
      });
      let mut type_args = expected_args.unwrap_or_default();
      while type_args.len() < usize::from(name == "Map") + 1 {
        type_args.push(self.fresh());
      }
      return if name == "Map" {
        Type::map(
          type_args.first().cloned().unwrap_or_else(Type::unknown),
          type_args.get(1).cloned().unwrap_or_else(Type::unknown),
        )
      } else {
        Type::set(type_args.first().cloned().unwrap_or_else(Type::unknown))
      };
    }
    // `new` on an `Extern` value performs `Js`.
    if self.resolve(&callee_ty).is_extern() {
      self.add_effect(native_js_app(), id);
    }
    Type::extern_()
  }

  /// Applies a built-in associated constructor (`Map::new()` /
  /// `Set::new()`): the result is the native collection, its type
  /// arguments fresh variables unless a turbofish pinned them; the
  /// constructor itself is pure. Arguments (JavaScript accepts an
  /// iterable) are inferred unchecked.
  fn apply_builtin_new(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    name: &str,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
  ) -> Type {
    let arity = if name == "Map" { 2 } else { 1 };
    let mut given: Vec<Type> = Vec::new();
    if !type_args.is_empty() {
      if type_args.len() == arity {
        given = type_args
          .iter()
          .map(|id| self.body_type(*id, false, IssueAt::Expr(call_id)))
          .collect();
      } else {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!(
            "expected {arity} type argument{}, found {}",
            if arity == 1 { "" } else { "s" },
            type_args.len()
          ),
          IssueAt::Expr(call_id),
        ));
      }
    }
    for arg in arg_refs {
      let _ = self.infer(arg.expr, None);
    }
    while given.len() < arity {
      given.push(self.fresh());
    }
    let result = if name == "Map" {
      let mut given = given.into_iter();
      let key = given.next().unwrap_or_else(Type::unknown);
      let value = given.next().unwrap_or_else(Type::unknown);
      Type::map(key, value)
    } else {
      Type::set(given.into_iter().next().unwrap_or_else(Type::unknown))
    };
    self
      .expr_types
      .insert(callee, Type::function(Vec::new(), result.clone()));
    self.call_rows.insert(call_id, EffectRow::empty());
    result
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
    self.hoist_local_fns(statements);
    for statement in statements {
      self.process_statement(statement);
    }
    let result = tail.map_or_else(Type::unit, |tail_id| self.infer(tail_id, expected));
    self.scopes.pop();
    (result, expected.is_some())
  }

  /// Types one `?` (propagate) operand and records how codegen
  /// must emit it: the operand's type decides `Option` vs `Result`
  /// (an `Extern`/`Unknown` operand stays `Dynamic`), and the
  /// early return is checked against the enclosing function's
  /// return type once that settles (see [`Self::check_propagates`]).
  fn propagate_result(&mut self, at: ExprId, inner: ExprId, operand: &Type) -> Type {
    let pruned = self.resolve(operand);
    let (result, kind, err) = if let Some(inner) = pruned.option_inner() {
      (inner, PropagateKind::Option, None)
    } else if let Some((ok, err)) = pruned.result_args() {
      (ok, PropagateKind::Result, Some(err))
    } else if let TypeData::Var(id) = pruned.data() {
      // An unconstrained operand is read as an `Option` of a fresh
      // inner type (the common case); the inner variable is
      // distinct from the operand variable so using the unwrapped
      // value does not rebind the operand itself.
      let id = *id;
      let inner = self.fresh();
      let option_ty = Type::option(inner.clone());
      let _ = self.bind_var(id, &option_ty);
      (inner, PropagateKind::Option, None)
    } else if matches!(pruned.data(), TypeData::Extern | TypeData::Unknown) {
      (pruned, PropagateKind::Dynamic, None)
    } else {
      self.issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        format!(
          "expected Option or Result, found {}",
          pruned.print_abbreviated()
        ),
        IssueAt::Expr(inner),
      ));
      (Type::extern_(), PropagateKind::Dynamic, None)
    };
    self.propagates.insert(at, kind);
    if kind != PropagateKind::Dynamic
      && let Some(ret) = self.return_stack.last().cloned()
    {
      self.propagate_checks.push(PropagateCheck {
        expr: at,
        kind,
        err,
        ret,
      });
    }
    result
  }

  /// Checks every deferred `?` against the return type its
  /// enclosing function settled on: an `Option` may only propagate
  /// out of an `Option`-returning function (an early `return` with
  /// no value is its `None`), a `Result<T, E>` only out of a
  /// `Result<_, E>` with the same error type, with a conversion
  /// hint for the mismatches a one-method fix repairs. An unsettled
  /// (still a variable), `Extern` or `Unknown` return is the
  /// interim hole and is not reported.
  fn check_propagates(&mut self) {
    for check in std::mem::take(&mut self.propagate_checks) {
      let ret = self.resolve(&check.ret);
      self.check_propagate_one(&check, &ret);
    }
  }

  fn check_propagate_one(&mut self, check: &PropagateCheck, ret: &Type) {
    let ret_pruned = self.prune(ret);
    let shown = ret_pruned.print_abbreviated();
    let hint = |message: String, issues: &mut Vec<TypeIssue>| {
      issues.push(TypeIssue::new(
        TYPE_MISMATCH_CODE,
        message,
        IssueAt::Expr(check.expr),
      ));
    };
    match check.kind {
      PropagateKind::Option => {
        if ret.option_inner().is_some()
          || matches!(
            ret.data(),
            TypeData::Var(_) | TypeData::Extern | TypeData::Unknown | TypeData::Never
          )
        {
          return;
        }
        let convert = if ret.result_args().is_some() {
          "; convert it first with `.okOr(...)`"
        } else {
          "; change the function to return an Option, or handle the absent case here with `match` or `.unwrapOr(...)`"
        };
        hint(
          format!(
            "`?` on an Option returns `None` early, so the function must return an Option, found {shown}{convert}"
          ),
          &mut self.issues,
        );
      },
      PropagateKind::Result => {
        if let Some((_, ret_err)) = ret.result_args() {
          let err = check.err.clone().unwrap_or_else(Type::unknown);
          if self.assignable_snapshot(&ret_err, &err) {
            return;
          }
          let err_shown = self.prune(&err).print_abbreviated();
          hint(
            format!(
              "`?` on a Result with error type {err_shown} returns its `Err` early, but the function returns {shown}; convert the error with `.mapErr(...)`"
            ),
            &mut self.issues,
          );
          return;
        }
        if matches!(
          ret.data(),
          TypeData::Var(_) | TypeData::Extern | TypeData::Unknown | TypeData::Never
        ) {
          return;
        }
        let convert = if ret.option_inner().is_some() {
          "; convert it first with `.ok()`"
        } else {
          "; change the function to return a Result, or handle the error here with `match` or `.unwrapOrElse(...)`"
        };
        hint(
          format!(
            "`?` on a Result returns its `Err` early, so the function must return a Result, found {shown}{convert}"
          ),
          &mut self.issues,
        );
      },
      PropagateKind::Dynamic => {},
    }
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
        TypeData::Extern | TypeData::Unknown => Type::extern_(),
        TypeData::Var(id) => {
          let id = *id;
          let int_ty = Type::int();
          let _ = self.bind_var(id, &int_ty);
          int_ty
        },
        _ => {
          let number_ty = Type::number();
          self.mismatch(IssueAt::Expr(at_id), &number_ty, &pruned);
          Type::extern_()
        },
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
      BinaryOp::Equal | BinaryOp::NotEqual => {
        if diagnose {
          self.check_equality(left, right, right_id);
        }
        Type::bool_()
      },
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

  /// ADR-0025: `==` needs two operands of the same type (modulo the
  /// `Int`/`Number` qualifier), and never works on a generic type
  /// parameter — generic code must take a comparison function.
  /// `Extern` (the interim JavaScript hole) and `Never` pass silently;
  /// inference variables bind to the other side.
  fn check_equality(&mut self, left: &Type, right: &Type, right_id: ExprId) {
    let left_pruned = self.resolve(left);
    let right_pruned = self.resolve(right);
    if left_pruned.is_extern()
      || right_pruned.is_extern()
      || left_pruned.is_never()
      || right_pruned.is_never()
    {
      return;
    }
    for side in [&left_pruned, &right_pruned] {
      if let TypeData::Param { name, .. } = side.data() {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!("`==` cannot compare values of generic type `{name}`"),
          IssueAt::Expr(right_id),
        ));
        return;
      }
    }
    if matches!(left_pruned.data(), TypeData::Var(_))
      || matches!(right_pruned.data(), TypeData::Var(_))
    {
      let (left_pruned, right_pruned) = (left_pruned.clone(), right_pruned.clone());
      let _ = self.assignable(&left_pruned, &right_pruned);
      return;
    }
    let numeric = |ty: &Type| matches!(ty.data(), TypeData::Int | TypeData::Number);
    if numeric(&left_pruned) && numeric(&right_pruned) {
      return;
    }
    if left_pruned == right_pruned || Self::equality_compatible(&left_pruned, &right_pruned, 0) {
      // A user nominal type compares structurally only with
      // `#[derive(Eq)]` (ADR-0009); without it `==` would be
      // reference equality, which togi does not offer. Core
      // `Option`/`Result`/`Array`/`Tuple`/record values compare
      // structurally by construction in codegen.
      let nominal = match (left_pruned.data(), right_pruned.data()) {
        (TypeData::Nominal { decl, name, .. }, _) | (_, TypeData::Nominal { decl, name, .. }) =>
          Some((decl, name)),
        _ => None,
      };
      if let Some((decl, name)) = nominal
        && decl.module != "core"
        && !self.nominal_derives_eq(decl)
      {
        self.issues.push(TypeIssue::new(
          TYPE_MISMATCH_CODE,
          format!("`==` on `{name}` requires `#[derive(Eq)]` on its declaration"),
          IssueAt::Expr(right_id),
        ));
      }
      if left_pruned != right_pruned {
        // Bind inference variables nested inside composite types
        // (e.g. `Option<x>` against `Option<Int>`) where they line up.
        let (left, right) = (left_pruned.clone(), right_pruned.clone());
        if !self.assignable_snapshot(&left, &right) {
          let _ = self.assignable_snapshot(&right, &left);
        }
      }
      return;
    }
    if Self::literal_kind(&left_pruned).is_some() || Self::literal_kind(&right_pruned).is_some() {
      let kinds = |ty: &Type| -> Vec<Option<&'static str>> {
        match ty.data() {
          TypeData::Union(members) => members.iter().map(Self::literal_kind).collect(),
          _ => vec![Self::literal_kind(ty)],
        }
      };
      let left_kinds = kinds(&left_pruned);
      let right_kinds = kinds(&right_pruned);
      let base_kind = |ty: &Type| match ty.data() {
        TypeData::Str => Some("String"),
        TypeData::Int | TypeData::Number => Some("number"),
        TypeData::Bool => Some("Bool"),
        _ => None,
      };
      let left_literal: Vec<&str> = left_kinds.iter().flatten().copied().collect();
      let right_literal: Vec<&str> = right_kinds.iter().flatten().copied().collect();
      let compatible = left_literal
        .iter()
        .any(|kind| right_literal.contains(kind) || base_kind(&right_pruned) == Some(*kind))
        || right_literal
          .iter()
          .any(|kind| left_literal.contains(kind) || base_kind(&left_pruned) == Some(*kind));
      if compatible {
        return;
      }
    }
    self.mismatch(IssueAt::Expr(right_id), &left_pruned, &right_pruned);
  }

  /// Whether two (already resolved) types can be the same type for
  /// `==`, treating a nested `Unknown`/inference variable/`Extern`/
  /// `Never` as compatible with anything. This lets `Some(None) ==
  /// Some(None)` (both `Option<Option<Unknown>>`) and
  /// `Some(Some(3)) == Some(None)` type-check: the bare `None`
  /// payload's type is `Unknown`, nested inside an otherwise equal
  /// shape. Structural shapes must line up component-wise.
  fn equality_compatible(left: &Type, right: &Type, depth: usize) -> bool {
    if depth > 64 {
      return left == right;
    }
    if left == right {
      return true;
    }
    let wildcard = |ty: &Type| {
      ty.is_extern() || ty.is_never() || ty.is_unknown() || matches!(ty.data(), TypeData::Var(_))
    };
    if wildcard(left) || wildcard(right) {
      return true;
    }
    match (left.data(), right.data()) {
      (TypeData::Int | TypeData::Number, TypeData::Int | TypeData::Number) => true,
      (TypeData::Array(e), TypeData::Array(f))
      | (TypeData::Set(e), TypeData::Set(f))
      | (TypeData::Promise(e), TypeData::Promise(f)) => Self::equality_compatible(e, f, depth + 1),
      (TypeData::Map(ek, ev), TypeData::Map(fk, fv)) =>
        Self::equality_compatible(ek, fk, depth + 1) && Self::equality_compatible(ev, fv, depth + 1),
      (TypeData::Tuple(es), TypeData::Tuple(fs)) =>
        es.len() == fs.len()
          && es
            .iter()
            .zip(fs.iter())
            .all(|(e, f)| Self::equality_compatible(e, f, depth + 1)),
      (TypeData::Record { fields: ef, .. }, TypeData::Record { fields: ff, .. }) =>
        ef.len() == ff.len()
          && ef.iter().all(|(name, field_ty)| {
            ff.iter()
              .find(|(other_name, _)| other_name == name)
              .is_some_and(|(_, other_ty)| Self::equality_compatible(field_ty, other_ty, depth + 1))
          }),
      (
        TypeData::Nominal {
          decl: ed, args: ea, ..
        },
        TypeData::Nominal {
          decl: fd, args: fa, ..
        },
      ) =>
        ed == fd
          && ea.len() == fa.len()
          && ea
            .iter()
            .zip(fa.iter())
            .all(|(e, f)| Self::equality_compatible(e, f, depth + 1)),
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
      ) =>
        ep.len() == fp.len()
          && ep
            .iter()
            .zip(fp.iter())
            .all(|(e, f)| Self::equality_compatible(e, f, depth + 1))
          && Self::equality_compatible(er, fr, depth + 1),
      (TypeData::Union(es), TypeData::Union(fs)) =>
        es.len() == fs.len()
          && es.iter().all(|e| {
            fs.iter()
              .any(|f| Self::equality_compatible(e, f, depth + 1))
          }),
      _ => false,
    }
  }

  /// The base kind of a literal type text (`'x'` → `String`, `1` →
  /// `number`, `true` → `Bool`).
  fn literal_kind(ty: &Type) -> Option<&'static str> {
    match ty.data() {
      TypeData::Literal(text) =>
        if text.starts_with('\'') || text.starts_with('"') {
          Some("String")
        } else if text == "true" || text == "false" {
          Some("Bool")
        } else {
          Some("number")
        },
      _ => None,
    }
  }

  /// Unifies one more branch type into an accumulated branch type for
  /// `if`/`match`/array literals without an expected type: a genuine
  /// disagreement is a mismatch at this branch, while compatible
  /// types widen (`Int` with `Number` gives `Number`).
  fn unify_branch(&mut self, at: ExprId, acc: &Type, other: &Type) -> Type {
    let joined = self.join_types(acc, other);
    let acc_pruned = self.resolve(acc);
    let other_pruned = self.resolve(other);
    let lenient = |ty: &Type| {
      ty.is_extern() || ty.is_never() || ty.is_unknown() || matches!(ty.data(), TypeData::Var(_))
    };
    if lenient(&acc_pruned)
      || lenient(&other_pruned)
      || self.assignable_snapshot(&acc_pruned, &other_pruned)
      || self.assignable_snapshot(&other_pruned, &acc_pruned)
    {
      return joined;
    }
    self.mismatch(IssueAt::Expr(at), &acc_pruned, &other_pruned);
    joined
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
    // String concatenation with `+`: both sides must be strings (a
    // variable binds to String; `Extern`/`Unknown` pass through the
    // interim hole).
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
      if diagnose {
        let string_ty = Type::string();
        for (side, side_id) in [(left, left_id), (right, right_id)] {
          if !matches!(
            side.data(),
            TypeData::Str
              | TypeData::Var(_)
              | TypeData::Extern
              | TypeData::Unknown
              | TypeData::Never
          ) {
            self.mismatch(IssueAt::Expr(side_id), &string_ty, side);
          }
        }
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

  /// A parameter pattern must match every value of the parameter
  /// type (`togi/refutable-parameter`): normalized with the match
  /// exhaustiveness machinery, the pattern is refutable when `_` is
  /// still useful against it. Subjects the analysis cannot read
  /// (still a variable after binding, `Unknown`/`Extern`, or a
  /// normalized pattern containing an opaque test) are not reported.
  fn check_refutable_parameter(&mut self, pattern: PatternId, subject: &Type) {
    let subject = self.resolve(subject);
    if matches!(
      subject.data(),
      TypeData::Var(_) | TypeData::Unknown | TypeData::Extern | TypeData::Never
    ) {
      return;
    }
    let normalized = self.normalize_pattern(pattern, &subject, 0);
    if pat_contains_opaque(&normalized) {
      return;
    }
    let useful = self.useful(
      &[vec![normalized]],
      &[Pat::Wildcard],
      std::slice::from_ref(&subject),
      &[0],
      0,
    );
    if useful.is_some() {
      self.issues.push(TypeIssue::new(
        REFUTABLE_PARAMETER_CODE,
        "refutable parameter pattern: a parameter pattern must match every value of its type",
        IssueAt::Pattern(pattern),
      ));
    }
  }

  /// Exhaustiveness and unreachable-arm analysis for one `match`
  /// (ticket 03), over the patterns normalized against the subject
  /// type. The analysis is Maranget's usefulness algorithm (as in
  /// rustc's `pattern_analysis`): a pattern vector `q` is *useful*
  /// against a matrix of earlier rows when some value matches `q`
  /// but no row. The match is exhaustive when `_` is not useful
  /// against the unguarded arms; an arm is unreachable when its
  /// pattern is not useful against the earlier unguarded arms (a
  /// guarded arm's pattern counts for reachability, never coverage).
  /// Subjects with no enumerable constructors (`Unknown`, `Extern`,
  /// `String`, `Number`, …) are exhaustive only through a catch-all
  /// arm: the witness `_` is then the missing pattern. `Extern` and
  /// `Unknown` subjects additionally never record the match as
  /// proven exhaustive, so codegen keeps their runtime throw.
  fn analyze_match(&mut self, match_id: ExprId, subject_ty: &Type, arms: &[togi_hir::MatchArm]) {
    let subject = self.resolve(subject_ty);
    if matches!(subject.data(), TypeData::Never) {
      self.exhaustive_matches.insert(match_id);
      return;
    }
    if arms.is_empty() {
      // A match with no arms is a syntax/lowering error already
      // (for example `let x = match y`); analyzing it would only
      // cascade a second diagnostic onto the broken construct.
      return;
    }
    let pats: Vec<Pat> = arms
      .iter()
      .map(|arm| self.normalize_pattern(arm.pattern, &subject, 0))
      .collect();
    // Unreachable arms (a warning; emission continues).
    let mut prior: Vec<Vec<Pat>> = Vec::new();
    for (arm, pat) in arms.iter().zip(&pats) {
      if self
        .useful(
          &prior,
          std::slice::from_ref(pat),
          std::slice::from_ref(&subject),
          std::slice::from_ref(&0),
          0,
        )
        .is_none()
      {
        self.issues.push(TypeIssue::warning(
          UNREACHABLE_ARM_CODE,
          "unreachable match arm: earlier arms already match this pattern",
          IssueAt::Pattern(arm.pattern),
        ));
      }
      if arm.guard.is_none() {
        prior.push(vec![pat.clone()]);
      }
    }
    // Coverage by the unguarded arms, collecting up to three missing
    // witnesses for the diagnostic.
    let mut rows: Vec<Vec<Pat>> = arms
      .iter()
      .zip(&pats)
      .filter(|(arm, _)| arm.guard.is_none())
      .map(|(_, pat)| vec![pat.clone()])
      .collect();
    let mut witnesses: Vec<String> = Vec::new();
    for _ in 0 .. 3 {
      match self.useful(
        &rows,
        &[Pat::Wildcard],
        std::slice::from_ref(&subject),
        std::slice::from_ref(&0),
        0,
      ) {
        Some(witness) => {
          witnesses.push(print_pat(&witness[0]));
          rows.push(witness);
        },
        None => break,
      }
    }
    if witnesses.is_empty() {
      let open_subject = matches!(subject.data(), TypeData::Extern | TypeData::Unknown);
      if !open_subject {
        self.exhaustive_matches.insert(match_id);
      }
    } else {
      let listing = witnesses
        .iter()
        .map(|witness| format!("`{witness}`"))
        .collect::<Vec<_>>()
        .join(", ");
      self.issues.push(TypeIssue::new(
        NON_EXHAUSTIVE_MATCH_CODE,
        format!(
          "non-exhaustive match: missing {listing}; add an arm for each missing pattern, or a `_` catch-all arm"
        ),
        IssueAt::Expr(match_id),
      ));
    }
  }

  /// The constructor information `target`'s fields carry in this
  /// pattern's context: declared fields with types instantiated by
  /// the subject's nominal arguments (or `Extern` when the subject
  /// names no such declaration).
  fn target_field_sigs(&mut self, target: &ConstructorTarget, subject: &Type) -> Vec<FieldSig> {
    let expected_args: Vec<Type> = match self.resolve(subject).data() {
      TypeData::Nominal { args, .. } => args.clone(),
      _ => Vec::new(),
    };
    let variant = (target.kind == ConstructorKind::Variant).then_some(target.name.as_str());
    self.constructor_origin(target, &[]).map_or_else(
      || {
        target
          .fields
          .iter()
          .map(|name| FieldSig {
            name: name.clone(),
            ty: Type::extern_(),
          })
          .collect::<Vec<_>>()
      },
      |origin| self.constructor_fields(origin, variant, &expected_args).0,
    )
  }

  /// Normalizes one pattern against a subject type for the
  /// exhaustiveness analysis: bindings and `_` become wildcards,
  /// constructors become [`Pat::Ctor`]s whose identity is the
  /// declaration (so variants of different enums never unify),
  /// literals become literal constructors, ranges of small integers
  /// expand to their literals, and a pattern that cannot be read
  /// against the subject (a type test on an opaque subject, a
  /// record pattern on `Unknown`, …) becomes [`Pat::Opaque`] — a
  /// specific test that covers nothing enumerable.
  #[allow(clippy::too_many_lines, reason = "one arm per pattern form")]
  fn normalize_pattern(&mut self, id: PatternId, subject: &Type, depth: usize) -> Pat {
    if depth > 128 {
      return Pat::Opaque;
    }
    let subject = self.resolve(subject);
    let Some(pattern) = self.body.patterns.get(id.index()).cloned() else {
      return Pat::Opaque;
    };
    match &pattern {
      Pattern::Bind { .. } | Pattern::Wildcard | Pattern::Rest => Pat::Wildcard,
      Pattern::Identifier { name, mutable } => {
        match self.effective_pattern_info(id) {
          Some(info) => self.normalize_ctor_pattern(id, &info, &subject, depth),
          // A PascalCase name resolution could not classify is an
          // unknown variant (already diagnosed): it binds nothing
          // and must not read as a catch-all here.
          None if !mutable && name.chars().next().is_some_and(char::is_uppercase) => Pat::Opaque,
          None => Pat::Wildcard,
        }
      },
      Pattern::Literal(literal) => Self::normalize_literal(literal, &subject),
      Pattern::Range {
        start,
        end,
        inclusive,
      } => self.normalize_range(*start, *end, *inclusive, &subject, depth),
      Pattern::Or(alternatives) => {
        let alternatives = alternatives.clone();
        Pat::Or(
          alternatives
            .iter()
            .map(|alt| self.normalize_pattern(*alt, &subject, depth + 1))
            .collect(),
        )
      },
      Pattern::Tuple(elements) => {
        let elements = elements.clone();
        match subject.data().clone() {
          TypeData::Tuple(elems) => {
            let mut args = Vec::new();
            for (index, element) in elements.iter().enumerate() {
              let elem_ty = elems.get(index).cloned().unwrap_or_else(Type::extern_);
              args.push(self.normalize_pattern(*element, &elem_ty, depth + 1));
            }
            while args.len() < elems.len() {
              args.push(Pat::Wildcard);
            }
            let arg_names = vec![None; args.len()];
            Pat::Ctor(CtorPat {
              id: CtorId::Tuple,
              args,
              arg_names,
              arg_types: elems,
            })
          },
          _ => Pat::Opaque,
        }
      },
      Pattern::Array(elements) => {
        let elements = elements.clone();
        match subject.data().clone() {
          TypeData::Array(elem) => {
            let elem_ty = (*elem).clone();
            let mut prefix = Vec::new();
            let mut suffix = Vec::new();
            let mut middle: Option<Pat> = None;
            let mut seen_rest = false;
            for element in &elements {
              match element {
                togi_hir::ArrayPatternElement::Pattern(sub) => {
                  let normalized = self.normalize_pattern(*sub, &elem_ty, depth + 1);
                  if seen_rest {
                    suffix.push(normalized);
                  } else {
                    prefix.push(normalized);
                  }
                },
                togi_hir::ArrayPatternElement::Rest(Some(sub)) => {
                  let array_ty = Type::array(elem_ty.clone());
                  middle = Some(self.normalize_pattern(*sub, &array_ty, depth + 1));
                  seen_rest = true;
                },
                togi_hir::ArrayPatternElement::Rest(None) => {
                  middle = Some(Pat::Wildcard);
                  seen_rest = true;
                },
              }
            }
            let exact = if seen_rest { None } else { Some(prefix.len()) };
            Pat::Array(ArrayData {
              prefix,
              middle: Box::new(middle.unwrap_or(Pat::Wildcard)),
              suffix,
              exact,
            })
          },
          _ => Pat::Opaque,
        }
      },
      Pattern::Record { fields, .. } => {
        let fields = fields.clone();
        match subject.data().clone() {
          TypeData::Record {
            fields: subject_fields,
            ..
          } => {
            let mut args = Vec::new();
            let mut arg_types = Vec::new();
            let mut arg_names = Vec::new();
            for (name, ty) in &subject_fields {
              arg_types.push(ty.clone());
              arg_names.push(Some(name.clone()));
              let sub = fields.iter().find(|field| field.key == *name);
              args.push(sub.map_or(Pat::Wildcard, |field| {
                self.normalize_pattern(field.pattern, ty, depth + 1)
              }));
            }
            Pat::Ctor(CtorPat {
              id: CtorId::Record,
              args,
              arg_names,
              arg_types,
            })
          },
          TypeData::Nominal {
            decl,
            args: decl_args,
            ..
          } => self
            .nominal_decl_origin(&decl, crate::signatures::DeclKind::Struct)
            .map_or(Pat::Opaque, |origin| {
              let (sigs, _) = self.constructor_fields(origin, None, &decl_args);
              let mut args = Vec::new();
              let mut arg_types = Vec::new();
              let mut arg_names = Vec::new();
              for sig in &sigs {
                arg_types.push(sig.ty.clone());
                arg_names.push(sig.name.clone());
                let sub = sig
                  .name
                  .as_ref()
                  .and_then(|name| fields.iter().find(|field| field.key == *name));
                args.push(sub.map_or(Pat::Wildcard, |field| {
                  self.normalize_pattern(field.pattern, &sig.ty, depth + 1)
                }));
              }
              Pat::Ctor(CtorPat {
                id: CtorId::Struct(decl.clone()),
                args,
                arg_names,
                arg_types,
              })
            }),
          _ => Pat::Opaque,
        }
      },
      Pattern::PathVariant {
        segments, fields, ..
      } => match self.resolved_patterns.get(&id).cloned() {
        Some(ResolvedPattern::Constructor(_)) => {
          let Some(info) = self.effective_pattern_info(id) else {
            return Pat::Opaque;
          };
          let _ = (segments, fields);
          self.normalize_ctor_pattern(id, &info, &subject, depth)
        },
        Some(ResolvedPattern::TypeTest) => {
          let segments = segments.clone();
          let fields = fields.clone();
          self.normalize_type_test(&segments, &fields, &subject, depth)
        },
        Some(ResolvedPattern::NumberConstant(constant)) => match subject.data() {
          TypeData::Number | TypeData::Int | TypeData::BigInt => Pat::Lit(match constant {
            togi_hir::NumberConstant::NaN => LitKey::Float(f64::NAN.to_bits()),
            togi_hir::NumberConstant::Infinity => LitKey::Float(f64::INFINITY.to_bits()),
          }),
          _ => Pat::Opaque,
        },
        None => Pat::Opaque,
      },
      Pattern::Unsupported { .. } => Pat::Opaque,
    }
  }

  /// The origin of the declaration `decl` when it is a declaration of
  /// `kind` in its module (the subject-side lookup of
  /// [`Self::candidate_decl`]).
  fn nominal_decl_origin(
    &self,
    decl: &crate::ty::DeclKey,
    kind: crate::signatures::DeclKind,
  ) -> Option<DeclOrigin> {
    let file = togi_db::package_file(self.db, self.package, decl.module.clone())?;
    let tree = togi_hir::module_item_tree(self.db, file);
    let origin = local_decl(&tree, file, &decl.name)?;
    (origin.kind == kind).then_some(origin)
  }

  /// The constructor pattern `info` (the effective, possibly
  /// inference-chosen target) matches against the subject.
  fn normalize_ctor_pattern(
    &mut self,
    _id: PatternId,
    info: &VariantPatternInfo,
    subject: &Type,
    depth: usize,
  ) -> Pat {
    let target = &info.target;
    match target.kind {
      ConstructorKind::Some | ConstructorKind::Ok | ConstructorKind::Err => {
        let payload = match target.kind {
          ConstructorKind::Some => subject.option_inner().unwrap_or_else(Type::extern_),
          ConstructorKind::Ok => subject
            .result_args()
            .map_or_else(Type::extern_, |(ok, _)| ok),
          _ => subject
            .result_args()
            .map_or_else(Type::extern_, |(_, err)| err),
        };
        let arg = info.fields.first().map_or(Pat::Wildcard, |field| {
          self.normalize_pattern(field.pattern, &payload, depth + 1)
        });
        Pat::Ctor(CtorPat {
          id: CtorId::Core(target.name.clone()),
          args: vec![arg],
          arg_names: vec![None],
          arg_types: vec![payload],
        })
      },
      ConstructorKind::None => Pat::Ctor(CtorPat {
        id: CtorId::Core("None".to_owned()),
        args: Vec::new(),
        arg_names: Vec::new(),
        arg_types: Vec::new(),
      }),
      ConstructorKind::Variant | ConstructorKind::Struct => {
        let sigs = self.target_field_sigs(target, subject);
        let origin_decl = self.candidate_decl(target);
        let mut args: Vec<Pat> = sigs.iter().map(|_| Pat::Wildcard).collect();
        let mut arg_types: Vec<Type> = sigs.iter().map(|sig| sig.ty.clone()).collect();
        let mut arg_names: Vec<Option<String>> = sigs.iter().map(|sig| sig.name.clone()).collect();
        if args.is_empty() && !target.fields.is_empty() {
          // No declaration was found; keep the written fields as
          // opaque arguments under the target's own shape.
          arg_types = target.fields.iter().map(|_| Type::extern_()).collect();
          arg_names.clone_from(&target.fields);
          args = target.fields.iter().map(|_| Pat::Wildcard).collect();
        }
        for field in &info.fields {
          let Some(index) = field_index_for_key(&target.fields, field.key.as_deref()) else {
            continue;
          };
          if index >= args.len() {
            continue;
          }
          args[index] = self.normalize_pattern(field.pattern, &arg_types[index].clone(), depth + 1);
        }
        let id = match target.kind {
          ConstructorKind::Variant => CtorId::Variant(
            origin_decl.unwrap_or_else(|| {
              crate::ty::DeclKey::new(target.enum_name.clone(), target.name.clone())
            }),
            target.name.clone(),
          ),
          _ => CtorId::Struct(origin_decl.unwrap_or_else(|| {
            crate::ty::DeclKey::new(self.file.path(self.db).to_owned(), target.name.clone())
          })),
        };
        Pat::Ctor(CtorPat {
          id,
          args,
          arg_names,
          arg_types,
        })
      },
    }
  }

  /// A literal pattern against its subject type.
  fn normalize_literal(literal: &togi_hir::LiteralPattern, subject: &Type) -> Pat {
    use togi_hir::LiteralPattern;
    match literal {
      LiteralPattern::Bool(value) => match subject.data() {
        TypeData::Bool => Pat::Ctor(CtorPat {
          id: CtorId::Bool(*value),
          args: Vec::new(),
          arg_names: Vec::new(),
          arg_types: Vec::new(),
        }),
        TypeData::Literal(text) => Pat::Lit(lit_key_from_type_text(text)),
        TypeData::Union(_) => Pat::Lit(LitKey::Bool(*value)),
        _ => Pat::Opaque,
      },
      LiteralPattern::String(value) => match subject.data() {
        TypeData::Str | TypeData::Literal(_) | TypeData::Union(_) =>
          Pat::Lit(LitKey::Str(value.clone())),
        _ => Pat::Opaque,
      },
      LiteralPattern::Number(text) => match subject.data() {
        TypeData::Number
        | TypeData::Int
        | TypeData::BigInt
        | TypeData::Literal(_)
        | TypeData::Union(_) => Pat::Lit(lit_key_number(text)),
        _ => Pat::Opaque,
      },
    }
  }

  /// A range pattern: small integer ranges expand to their literal
  /// patterns (so `3..=5` after a `4` arm is still useful); anything
  /// else becomes one opaque literal constructor.
  fn normalize_range(
    &self,
    start: PatternId,
    end: PatternId,
    inclusive: bool,
    subject: &Type,
    _depth: usize,
  ) -> Pat {
    let numeric_subject = matches!(
      subject.data(),
      TypeData::Number | TypeData::Int | TypeData::BigInt
    );
    if !numeric_subject {
      return Pat::Opaque;
    }
    let endpoint = |id: PatternId| match self.body.patterns.get(id.index()) {
      Some(Pattern::Literal(togi_hir::LiteralPattern::Number(text))) => parse_int_literal(text),
      _ => None,
    };
    let (Some(lo), Some(hi)) = (endpoint(start), endpoint(end)) else {
      return Pat::Lit(LitKey::Range(format!(
        "{}..{}{}",
        self.pattern_text(start),
        if inclusive { "=" } else { "" },
        self.pattern_text(end)
      )));
    };
    let last = if inclusive { hi } else { hi.saturating_sub(1) };
    if last < lo {
      return Pat::Or(Vec::new());
    }
    let span = last.saturating_sub(lo);
    if span > 1024 {
      return Pat::Lit(LitKey::Range(format!("{lo}..={last}")));
    }
    Pat::Or(
      (lo ..= last)
        .map(|value| Pat::Lit(LitKey::Int(value)))
        .collect(),
    )
  }

  fn pattern_text(&self, id: PatternId) -> String {
    match self.body.patterns.get(id.index()) {
      Some(Pattern::Literal(togi_hir::LiteralPattern::Number(text))) => text.clone(),
      _ => "_".to_owned(),
    }
  }

  /// A type-test pattern (`String(s)`): against a subject of the
  /// tested category it matches everything (its sub-pattern decides);
  /// against a disjoint concrete subject it matches nothing; against
  /// an opaque subject (`Unknown` decoding, ADR-0004) it is a
  /// specific test that covers nothing enumerable.
  fn normalize_type_test(
    &mut self,
    segments: &[String],
    fields: &[togi_hir::PathVariantField],
    subject: &Type,
    depth: usize,
  ) -> Pat {
    let test = segments.first().map_or_default(String::as_str);
    let matches_category = matches!(
      (test, subject.data()),
      ("String", TypeData::Str)
        | ("Number", TypeData::Number | TypeData::Int)
        | ("Int", TypeData::Int)
        | ("BigInt", TypeData::BigInt)
        | ("Bool", TypeData::Bool)
        | ("Array", TypeData::Array(_))
        | ("Map", TypeData::Map(..))
        | ("Set", TypeData::Set(_))
    );
    let opaque_subject = matches!(
      subject.data(),
      TypeData::Unknown
        | TypeData::Extern
        | TypeData::Var(_)
        | TypeData::Param { .. }
        | TypeData::Never
    );
    if !matches_category {
      return if opaque_subject {
        Pat::Opaque
      } else {
        Pat::Never
      };
    }
    fields.first().map_or(Pat::Wildcard, |field| {
      self.normalize_pattern(field.pattern, subject, depth + 1)
    })
  }

  /// The pattern information inference resolved for `id`: its final
  /// choice when one was recorded, else resolution's classification.
  fn effective_pattern_info(&self, id: PatternId) -> Option<VariantPatternInfo> {
    if let Some(info) = self.pattern_choices.get(&id) {
      return Some(info.clone());
    }
    match self.resolved_patterns.get(&id) {
      Some(ResolvedPattern::Constructor(info)) => Some(info.clone()),
      _ => None,
    }
  }

  /// The constructors of one subject type's domain (Maranget's
  /// signature), for splitting a wildcard column. Only domains with
  /// finitely many constructors report `complete_possible`; the
  /// caller decides completeness from which constructors the matrix
  /// column actually mentions. Arrays split by length: exact
  /// lengths up to the largest length any pattern in the column
  /// distinguishes, then one unbounded length.
  #[allow(clippy::too_many_lines, reason = "one arm per subject-type domain")]
  fn domain_for(&mut self, ty: &Type, column: &[Pat], min_len: usize) -> DomainInfo {
    let ty = self.resolve(ty);
    match ty.data().clone() {
      TypeData::Bool => DomainInfo {
        ctors: [true, false]
          .into_iter()
          .map(|value| CtorInfo {
            id: CtorId::Bool(value),
            arg_types: Vec::new(),
            arg_names: Vec::new(),
          })
          .collect(),
        complete_possible: true,
      },
      TypeData::Unit => DomainInfo {
        ctors: vec![CtorInfo {
          id: CtorId::Unit,
          arg_types: Vec::new(),
          arg_names: Vec::new(),
        }],
        complete_possible: true,
      },
      TypeData::Tuple(elems) => DomainInfo {
        ctors: vec![CtorInfo {
          id: CtorId::Tuple,
          arg_names: vec![None; elems.len()],
          arg_types: elems,
        }],
        complete_possible: true,
      },
      TypeData::Record { fields, .. } => DomainInfo {
        ctors: vec![CtorInfo {
          id: CtorId::Record,
          arg_types: fields
            .iter()
            .map(|(_, field_ty)| field_ty.clone())
            .collect(),
          arg_names: fields.iter().map(|(name, _)| Some(name.clone())).collect(),
        }],
        complete_possible: true,
      },
      TypeData::Array(elem) => Self::array_domain((*elem).clone(), column, min_len),
      TypeData::Nominal { decl, args, .. } =>
        if decl.module == "core" {
          Self::core_domain(&decl.name, &args)
        } else {
          match self.nominal_decl_origin(&decl, crate::signatures::DeclKind::Enum) {
            Some(origin) => {
              let enums = enum_variants(self.db, self.package, origin.file, origin.item);
              let ctors = enums
                .variants
                .iter()
                .map(|variant| {
                  let (fields, _) = self.constructor_fields(origin, Some(&variant.name), &args);
                  CtorInfo {
                    id: CtorId::Variant(decl.clone(), variant.name.clone()),
                    arg_types: fields.iter().map(|field| field.ty.clone()).collect(),
                    arg_names: fields.iter().map(|field| field.name.clone()).collect(),
                  }
                })
                .collect();
              DomainInfo {
                ctors,
                complete_possible: true,
              }
            },
            None => match self.nominal_decl_origin(&decl, crate::signatures::DeclKind::Struct) {
              Some(origin) => {
                let fields = struct_fields(self.db, self.package, origin.file, origin.item);
                let inst = self.instantiate_fields(&fields.owner, &fields.generic_params, &args);
                DomainInfo {
                  ctors: vec![CtorInfo {
                    id: CtorId::Struct(decl.clone()),
                    arg_types: fields
                      .fields
                      .iter()
                      .map(|field| Self::subst_params(&inst, &field.ty))
                      .collect(),
                    arg_names: fields
                      .fields
                      .iter()
                      .map(|field| field.name.clone())
                      .collect(),
                  }],
                  complete_possible: true,
                }
              },
              None => DomainInfo::opaque(),
            },
          }
        },
      TypeData::Literal(text) => DomainInfo {
        ctors: vec![CtorInfo {
          id: CtorId::Lit(lit_key_from_type_text(&text)),
          arg_types: Vec::new(),
          arg_names: Vec::new(),
        }],
        complete_possible: true,
      },
      TypeData::Union(members) => {
        if !members.is_empty()
          && members
            .iter()
            .all(|member| matches!(member.data(), TypeData::Literal(_)))
        {
          DomainInfo {
            ctors: members
              .iter()
              .filter_map(|member| match member.data() {
                TypeData::Literal(text) => Some(CtorInfo {
                  id: CtorId::Lit(lit_key_from_type_text(text)),
                  arg_types: Vec::new(),
                  arg_names: Vec::new(),
                }),
                _ => None,
              })
              .collect(),
            complete_possible: true,
          }
        } else {
          DomainInfo::opaque()
        }
      },
      _ => DomainInfo::opaque(),
    }
  }

  fn core_domain(name: &str, args: &[Type]) -> DomainInfo {
    let unknown = || Type::unknown();
    let core = |variant: &str, arg_types: Vec<Type>| CtorInfo {
      id: CtorId::Core(variant.to_owned()),
      arg_types,
      arg_names: vec![None],
    };
    match name {
      "Option" => DomainInfo {
        ctors: vec![
          core("Some", vec![args.first().cloned().unwrap_or_else(unknown)]),
          CtorInfo {
            id: CtorId::Core("None".to_owned()),
            arg_types: Vec::new(),
            arg_names: Vec::new(),
          },
        ],
        complete_possible: true,
      },
      "Result" => DomainInfo {
        ctors: vec![
          core("Ok", vec![args.first().cloned().unwrap_or_else(unknown)]),
          core("Err", vec![args.get(1).cloned().unwrap_or_else(unknown)]),
        ],
        complete_possible: true,
      },
      _ => DomainInfo::opaque(),
    }
  }

  /// An array domain split by length (see [`Self::domain_for`]).
  fn array_domain(elem: Type, column: &[Pat], min_len: usize) -> DomainInfo {
    fn visit(pat: &Pat, bounds: &mut (usize, usize)) {
      match pat {
        Pat::Array(ap) => {
          let length = ap.exact.unwrap_or(ap.prefix.len() + ap.suffix.len());
          bounds.0 = bounds.0.max(length);
          bounds.1 = bounds.1.max(ap.suffix.len());
        },
        Pat::Or(alternatives) =>
          for alternative in alternatives {
            visit(alternative, bounds);
          },
        _ => {},
      }
    }
    let mut bounds = (0_usize, 0_usize);
    for pat in column {
      visit(pat, &mut bounds);
    }
    let bound = min_len + bounds.0.saturating_sub(min_len).min(64);
    let max_suffix = bounds.1;
    let mut ctors: Vec<CtorInfo> = (min_len ..= bound)
      .map(|length| CtorInfo {
        id: CtorId::ArrayExact(length),
        arg_types: vec![elem.clone(); length],
        arg_names: vec![None; length],
      })
      .collect();
    let lo = bound + 1;
    let front = lo.saturating_sub(max_suffix);
    let mut tail_types = vec![elem.clone(); front];
    tail_types.push(Type::array(elem));
    let mut tail_names = vec![None; front];
    tail_names.push(None);
    ctors.push(CtorInfo {
      id: CtorId::ArrayInterval { lo, front },
      arg_types: tail_types,
      arg_names: tail_names,
    });
    DomainInfo {
      ctors,
      complete_possible: true,
    }
  }

  /// Maranget's usefulness check: whether some value matches
  /// `query` but no row of `matrix`, returning a witness vector
  /// (in pattern form) when one exists. `mins` runs parallel to
  /// `tys`: the minimum length of each array column (nonzero only
  /// for an unbounded segment's tail argument).
  /// [`Self::useful_inner`] with cycle detection: a state repeated
  /// on the current path (a suffix array pattern over the
  /// unbounded length reduces to itself) reads as not useful —
  /// the coinductive fixed point — instead of descending forever.
  fn useful(
    &mut self,
    matrix: &[Vec<Pat>],
    query: &[Pat],
    tys: &[Type],
    mins: &[usize],
    depth: usize,
  ) -> Option<Vec<Pat>> {
    let key = (matrix.to_vec(), query.to_vec(), tys.to_vec(), mins.to_vec());
    if !self.useful_active.insert(key.clone()) {
      return None;
    }
    let result = self.useful_inner(matrix, query, tys, mins, depth);
    self.useful_active.remove(&key);
    result
  }

  #[allow(clippy::too_many_lines, reason = "one arm per query-head shape")]
  fn useful_inner(
    &mut self,
    matrix: &[Vec<Pat>],
    query: &[Pat],
    tys: &[Type],
    mins: &[usize],
    depth: usize,
  ) -> Option<Vec<Pat>> {
    if depth > 256 {
      return Some(query.iter().map(|_| Pat::Wildcard).collect());
    }
    // A row of wildcards in every column matches every value `query`
    // could match. Besides being sound, this shortcut is what keeps
    // the check terminating on recursive types (`Array<Array<…>>`
    // columns recur under wildcard splitting).
    if matrix
      .iter()
      .any(|row| row.len() == query.len() && row.iter().all(is_wildcard_pat))
    {
      return None;
    }
    let Some((first_ty, rest_tys)) = tys.split_first() else {
      return if matrix.is_empty() {
        Some(Vec::new())
      } else {
        None
      };
    };
    let first_min = mins.first().copied().unwrap_or(0);
    let rest_mins: &[usize] = mins.get(1 ..).unwrap_or(&[]);
    let Some((first, rest)) = query.split_first() else {
      return if matrix.is_empty() {
        Some(Vec::new())
      } else {
        None
      };
    };
    match first {
      Pat::Never => None,
      Pat::Or(alternatives) => {
        for alternative in alternatives {
          let mut query2: Vec<Pat> = vec![alternative.clone()];
          query2.extend(rest.iter().cloned());
          if let Some(witness) = self.useful(matrix, &query2, tys, mins, depth + 1) {
            return Some(witness);
          }
        }
        None
      },
      Pat::Ctor(ctor) => {
        let specialized = specialize_matrix(matrix, &ctor.id, ctor.args.len());
        let mut query2: Vec<Pat> = ctor.args.clone();
        query2.extend(rest.iter().cloned());
        let mut tys2: Vec<Type> = ctor.arg_types.clone();
        while tys2.len() < ctor.args.len() {
          tys2.push(Type::extern_());
        }
        tys2.extend(rest_tys.iter().cloned());
        let mut mins2 = ctor_arg_mins(&ctor.id, ctor.args.len());
        mins2.extend(rest_mins.iter().copied());
        let witness = self.useful(&specialized, &query2, &tys2, &mins2, depth + 1)?;
        let (ctor_args, rest_witness) = witness.split_at(ctor.args.len().min(witness.len()));
        let mut ctor_witness = ctor.clone();
        ctor_witness.args = ctor_args.to_vec();
        let mut out = vec![Pat::Ctor(ctor_witness)];
        out.extend(rest_witness.iter().cloned());
        Some(out)
      },
      Pat::Array(ap) => {
        let mut column: Vec<Pat> = matrix
          .iter()
          .filter_map(|row| row.first().cloned())
          .collect();
        column.push(first.clone());
        let elem_ty = match first_ty.data() {
          TypeData::Array(elem) => (**elem).clone(),
          _ => Type::unknown(),
        };
        let domain = Self::array_domain(elem_ty, &column, first_min);
        for ctor in &domain.ctors {
          let Some(args) = specialize_array_pat(ap, &ctor.id) else {
            continue;
          };
          let specialized = specialize_matrix(matrix, &ctor.id, ctor.arg_types.len());
          let mut query2 = args;
          query2.extend(rest.iter().cloned());
          let mut tys2 = ctor.arg_types.clone();
          tys2.extend(rest_tys.iter().cloned());
          let mut mins2 = ctor_arg_mins(&ctor.id, ctor.arg_types.len());
          mins2.extend(rest_mins.iter().copied());
          if let Some(witness) = self.useful(&specialized, &query2, &tys2, &mins2, depth + 1)
            && let Some((ctor_args, rest_witness)) = witness.split_at_checked(ctor.arg_types.len())
          {
            let mut out = vec![Pat::Ctor(CtorPat {
              id: ctor.id.clone(),
              args: ctor_args.to_vec(),
              arg_names: ctor.arg_names.clone(),
              arg_types: ctor.arg_types.clone(),
            })];
            out.extend(rest_witness.iter().cloned());
            return Some(out);
          }
        }
        None
      },
      Pat::Wildcard => {
        let column: Vec<Pat> = matrix
          .iter()
          .filter_map(|row| row.first().cloned())
          .collect();
        let domain = self.domain_for(first_ty, &column, first_min);
        if domain.complete_possible
          && domain
            .ctors
            .iter()
            .all(|ctor| signature_covers(matrix, ctor))
        {
          for ctor in &domain.ctors {
            let specialized = specialize_matrix(matrix, &ctor.id, ctor.arg_types.len());
            let mut query2: Vec<Pat> = ctor.arg_types.iter().map(|_| Pat::Wildcard).collect();
            query2.extend(rest.iter().cloned());
            let mut tys2 = ctor.arg_types.clone();
            tys2.extend(rest_tys.iter().cloned());
            let mut mins2 = ctor_arg_mins(&ctor.id, ctor.arg_types.len());
            mins2.extend(rest_mins.iter().copied());
            if let Some(witness) = self.useful(&specialized, &query2, &tys2, &mins2, depth + 1)
              && let Some((ctor_args, rest_witness)) =
                witness.split_at_checked(ctor.arg_types.len())
            {
              let mut out = vec![Pat::Ctor(CtorPat {
                id: ctor.id.clone(),
                args: ctor_args.to_vec(),
                arg_names: ctor.arg_names.clone(),
                arg_types: ctor.arg_types.clone(),
              })];
              out.extend(rest_witness.iter().cloned());
              return Some(out);
            }
          }
          return None;
        }
        // Incomplete signature: the default matrix decides, and a
        // missing constructor (or `_` for open domains) is the
        // witness head.
        let default = default_matrix(matrix);
        let witness = self.useful(&default, rest, rest_tys, rest_mins, depth + 1)?;
        let head = if domain.complete_possible {
          domain
            .ctors
            .iter()
            .find(|ctor| !signature_covers(matrix, ctor))
            .map_or(Pat::Wildcard, |missing| {
              Pat::Ctor(CtorPat {
                id: missing.id.clone(),
                args: missing.arg_types.iter().map(|_| Pat::Wildcard).collect(),
                arg_names: missing.arg_names.clone(),
                arg_types: missing.arg_types.clone(),
              })
            })
        } else {
          Pat::Wildcard
        };
        let mut out = vec![head];
        out.extend(witness);
        Some(out)
      },
      Pat::Lit(key) => {
        let ctor_id = CtorId::Lit(key.clone());
        let specialized = specialize_matrix(matrix, &ctor_id, 0);
        let witness = self.useful(&specialized, rest, rest_tys, rest_mins, depth + 1)?;
        let mut out = vec![first.clone()];
        out.extend(witness);
        Some(out)
      },
      Pat::Opaque => {
        let default = default_matrix(matrix);
        let witness = self.useful(&default, rest, rest_tys, rest_mins, depth + 1)?;
        let mut out = vec![Pat::Opaque];
        out.extend(witness);
        Some(out)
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

  /// The runtime field keys of a constructor pattern's written fields
  /// against `target`, mirroring resolution's assignment (explicit
  /// name, punning, then declaration order) without diagnostics: for
  /// a bare variant inference chose among several candidates, the
  /// keys resolution assigned belong to its first candidate.
  fn recompute_pattern_fields(
    &self,
    target: &ConstructorTarget,
    pattern: &Pattern,
  ) -> Vec<VariantPatternField> {
    let written = match pattern {
      Pattern::PathVariant { fields, .. } => fields.clone(),
      _ => Vec::new(),
    };
    let mut assigned = vec![false; target.fields.len()];
    let mut fields = Vec::new();
    for field in &written {
      let bind_name = match self.body.patterns.get(field.pattern.index()) {
        Some(Pattern::Bind { name, .. } | Pattern::Identifier { name, .. }) => Some(name.clone()),
        _ => None,
      };
      let (index, fallback): (Option<usize>, String) = field.name.as_ref().map_or_else(
        || {
          let named_index = bind_name.as_deref().and_then(|name| {
            target
              .fields
              .iter()
              .position(|field_name| field_name.as_deref() == Some(name))
          });
          let index = named_index
            .filter(|index| !assigned[*index])
            .or_else(|| assigned.iter().position(|done| !*done));
          (index, bind_name.unwrap_or_default())
        },
        |key_name| {
          let index = target
            .fields
            .iter()
            .position(|field_name| field_name.as_deref() == Some(key_name.as_str()));
          (index, key_name.clone())
        },
      );
      if let Some(index) = index {
        assigned[index] = true;
      }
      fields.push(VariantPatternField {
        key: pattern_field_runtime_key(target, index, &fallback),
        pattern: field.pattern,
      });
    }
    fields
  }

  fn bind_resolved_pattern(
    &mut self,
    id: PatternId,
    pattern: &Pattern,
    resolved: &ResolvedPattern,
    subject: &Type,
  ) {
    match resolved {
      ResolvedPattern::Constructor(info) => {
        // A bare variant several enums provide: the subject type
        // chooses (ADR-0023), and the field keys are recomputed
        // against the chosen target.
        let effective: VariantPatternInfo = if let Some(candidates) =
          self.pattern_candidates.get(&id).cloned()
        {
          let name = candidates.first().expect("candidates exist").name.clone();
          let chosen = self.choose_variant(&candidates, Some(subject), IssueAt::Pattern(id), &name);
          let recomputed = VariantPatternInfo {
            fields: self.recompute_pattern_fields(&chosen, pattern),
            target: chosen,
          };
          self.pattern_choices.insert(id, recomputed.clone());
          recomputed
        } else {
          info.clone()
        };
        let info = &effective;
        let target = &info.target;
        // Core `Option`/`Result` patterns bind the payload type
        // directly (there is no declaration to look fields up in).
        let resolved_subject = self.resolve(subject);
        let core_payload = match target.kind {
          ConstructorKind::Some => resolved_subject.option_inner(),
          ConstructorKind::Ok => resolved_subject.result_args().map(|(ok, _)| ok),
          ConstructorKind::Err => resolved_subject.result_args().map(|(_, err)| err),
          ConstructorKind::None | ConstructorKind::Struct | ConstructorKind::Variant => None,
        };
        if let Some(payload) = core_payload {
          for field in &info.fields {
            self.bind_pattern(field.pattern, payload.clone());
          }
          return;
        }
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

/// One usefulness state: (matrix, query, column types, column
/// minimum lengths), the recursion key of [`Checker::useful`].
type UsefulState = (Vec<Vec<Pat>>, Vec<Pat>, Vec<Type>, Vec<usize>);

/// A pattern normalized for exhaustiveness analysis (see
/// [`Checker::analyze_match`]). Bindings and `_` are wildcards;
/// a constructor pattern carries its argument types (for the
/// nested columns) and field names (for witness printing).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Pat {
  Wildcard,
  /// Matches nothing (a type test against a disjoint concrete type).
  Never,
  /// A specific test that covers nothing enumerable (a type test
  /// or structural pattern against an opaque subject).
  Opaque,
  Lit(LitKey),
  Ctor(CtorPat),
  Array(ArrayData),
  Or(Vec<Self>),
}

/// One array pattern normalized as prefix elements, a middle-slice
/// pattern, and suffix elements (exact-length when `exact` is set,
/// in which case the middle is empty).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ArrayData {
  prefix: Vec<Pat>,
  middle: Box<Pat>,
  suffix: Vec<Pat>,
  exact: Option<usize>,
}

/// A constructor pattern (or a witness constructor).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CtorPat {
  id: CtorId,
  args: Vec<Pat>,
  arg_names: Vec<Option<String>>,
  arg_types: Vec<Type>,
}

/// A literal constructor key. Numbers compare by value
/// (`SameValueZero`, ADR-0025): integers as integers, other
/// numbers by bit pattern with `-0` canonicalized to `0`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum LitKey {
  Str(String),
  Bool(bool),
  Int(i128),
  Float(u64),
  BigInt(String),
  /// A range that did not expand (opaque literal identity).
  Range(String),
}

/// The identity of a constructor in a domain signature. Enum
/// variants carry their declaration, so same-named variants of
/// different enums never unify; arrays split by length.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CtorId {
  Variant(crate::ty::DeclKey, String),
  Struct(crate::ty::DeclKey),
  /// `Some` / `None` / `Ok` / `Err`.
  Core(String),
  Tuple,
  Record,
  Bool(bool),
  Unit,
  Lit(LitKey),
  ArrayExact(usize),
  ArrayInterval {
    /// The smallest length in the unbounded segment.
    lo: usize,
    /// How many leading elements the segment's arguments split off
    /// before the tail-array argument: the segment start minus the
    /// longest suffix any pattern in the column carries, so suffix
    /// elements always land in the tail slice.
    front: usize,
  },
}

/// One constructor of a domain signature.
#[derive(Debug, Clone)]
struct CtorInfo {
  id: CtorId,
  arg_types: Vec<Type>,
  arg_names: Vec<Option<String>>,
}

/// A domain signature: its constructors, and whether they could
/// jointly be complete (finite domains). Open domains (`String`,
/// `Unknown`, …) report no constructors and never complete.
#[derive(Debug, Clone)]
struct DomainInfo {
  ctors: Vec<CtorInfo>,
  complete_possible: bool,
}

impl DomainInfo {
  const fn opaque() -> Self {
    Self {
      ctors: Vec::new(),
      complete_possible: false,
    }
  }
}

/// Whether `pat` matches every value of its column type.
fn is_wildcard_pat(pat: &Pat) -> bool {
  match pat {
    Pat::Wildcard => true,
    Pat::Or(alternatives) => !alternatives.is_empty() && alternatives.iter().all(is_wildcard_pat),
    Pat::Array(ap) =>
      ap.exact.is_none()
        && ap.prefix.is_empty()
        && ap.suffix.is_empty()
        && matches!(ap.middle.as_ref(), Pat::Wildcard),
    _ => false,
  }
}

/// The default matrix: rows headed by a wildcard, column dropped.
fn default_matrix(matrix: &[Vec<Pat>]) -> Vec<Vec<Pat>> {
  matrix
    .iter()
    .filter_map(|row| match row.split_first() {
      Some((first, _)) if is_wildcard_pat(first) => Some(row[1 ..].to_vec()),
      _ => None,
    })
    .collect()
}

/// Whether any row of `matrix` matches constructor `ctor`.
fn signature_covers(matrix: &[Vec<Pat>], ctor: &CtorInfo) -> bool {
  matrix.iter().any(|row| {
    row.split_first().is_some_and(|(first, rest)| {
      !specialize_pat(first, rest, &ctor.id, ctor.arg_types.len()).is_empty()
    })
  })
}

/// Specializes every row of `matrix` by constructor `ctor_id`
/// (Maranget's `S(·, c)`): rows headed by that constructor unwrap
/// to their arguments, wildcard rows expand to wildcards, and
/// other rows drop out.
fn specialize_matrix(matrix: &[Vec<Pat>], ctor_id: &CtorId, argc: usize) -> Vec<Vec<Pat>> {
  let mut out = Vec::new();
  for row in matrix {
    if let Some((first, rest)) = row.split_first() {
      out.extend(specialize_pat(first, rest, ctor_id, argc));
    }
  }
  out
}

fn specialize_pat(pat: &Pat, rest: &[Pat], ctor_id: &CtorId, argc: usize) -> Vec<Vec<Pat>> {
  match pat {
    Pat::Ctor(ctor) if ctor.id == *ctor_id => {
      let mut ctor_args = ctor.args.clone();
      ctor_args.resize(argc, Pat::Wildcard);
      ctor_args.truncate(argc);
      let mut row = ctor_args;
      row.extend_from_slice(rest);
      vec![row]
    },
    Pat::Lit(key) if *ctor_id == CtorId::Lit(key.clone()) => vec![rest.to_vec()],
    Pat::Array(ap) => specialize_array_pat(ap, ctor_id).map_or_else(Vec::new, |mut args| {
      args.extend_from_slice(rest);
      vec![args]
    }),
    Pat::Or(alternatives) => alternatives
      .iter()
      .flat_map(|alternative| specialize_pat(alternative, rest, ctor_id, argc))
      .collect(),
    Pat::Wildcard if is_wildcard_pat(pat) => {
      let mut row = vec![Pat::Wildcard; argc];
      row.extend_from_slice(rest);
      vec![row]
    },
    _ => Vec::new(),
  }
}

/// Specializes an array pattern by a length constructor: exact
/// lengths take elements front and back from the pattern; the
/// unbounded length takes that many leading elements (the segment's
/// `front` count, chosen so suffix elements always fall in the tail
/// slice), then a tail-array pattern for the remainder. A
/// middle-slice pattern other than a wildcard (or one matching only
/// the empty slice) does not specialize against the unbounded
/// length when its prefix is shorter than the front count.
fn specialize_array_pat(ap: &ArrayData, ctor_id: &CtorId) -> Option<Vec<Pat>> {
  let middle_is_wildcard = matches!(ap.middle.as_ref(), Pat::Wildcard);
  let middle_matches_empty = matches!(
    ap.middle.as_ref(),
    Pat::Array(inner)
      if inner.exact == Some(0) && inner.prefix.is_empty() && inner.suffix.is_empty()
  );
  match ctor_id {
    CtorId::ArrayExact(length) => {
      let length = *length;
      let min = ap.prefix.len() + ap.suffix.len();
      if ap.exact.is_some_and(|exact| exact != length) || length < min {
        return None;
      }
      if !(middle_is_wildcard || (length == min && middle_matches_empty)) {
        return None;
      }
      let mut args = vec![Pat::Wildcard; length];
      for (index, pat) in ap.prefix.iter().enumerate() {
        args[index] = pat.clone();
      }
      for (offset, pat) in ap.suffix.iter().enumerate() {
        args[length - ap.suffix.len() + offset] = pat.clone();
      }
      Some(args)
    },
    CtorId::ArrayInterval { front, .. } => {
      if ap.exact.is_some() {
        return None;
      }
      let front = *front;
      if !middle_is_wildcard && ap.prefix.len() < front {
        return None;
      }
      let mut args: Vec<Pat> = (0 .. front)
        .map(|index| ap.prefix.get(index).cloned().unwrap_or(Pat::Wildcard))
        .collect();
      let tail = if ap.prefix.len() >= front {
        ArrayData {
          prefix: ap.prefix[front ..].to_vec(),
          middle: ap.middle.clone(),
          suffix: ap.suffix.clone(),
          exact: None,
        }
      } else {
        ArrayData {
          prefix: Vec::new(),
          middle: Box::new(Pat::Wildcard),
          suffix: ap.suffix.clone(),
          exact: None,
        }
      };
      args.push(Pat::Array(tail));
      Some(args)
    },
    _ => None,
  }
}

/// The minimum lengths of a constructor's argument columns: all
/// zero except an unbounded array segment's tail argument,
/// which holds at least `lo - front` elements (the segment's
/// lengths minus the leading elements split off). Without this,
/// a tail shorter than any segment value allows would read as a
/// spurious missing pattern.
fn ctor_arg_mins(id: &CtorId, argc: usize) -> Vec<usize> {
  let mut mins = vec![0; argc];
  if let CtorId::ArrayInterval { lo, front } = id
    && let Some(last) = mins.last_mut()
  {
    *last = lo - front;
  }
  mins
}

/// The declared-field index a pattern field's runtime key names.
fn field_index_for_key(fields: &[Option<String>], key: Option<&str>) -> Option<usize> {
  match key {
    None => (!fields.is_empty()).then_some(0),
    Some(key) => {
      if let Some(index) = fields
        .iter()
        .position(|field| field.as_deref() == Some(key))
      {
        return Some(index);
      }
      if key == "value" && fields.len() == 1 {
        return Some(0);
      }
      key
        .parse::<usize>()
        .ok()
        .filter(|index| *index < fields.len())
    },
  }
}

/// Parses an integer literal spelling (`1_000`, `0xFF`, `-1`) to
/// its value.
fn parse_int_literal(text: &str) -> Option<i128> {
  let clean: String = text.chars().filter(|ch| *ch != '_').collect();
  let (sign, rest) = clean.strip_prefix('-').map_or_else(
    || (1_i128, clean.strip_prefix('+').unwrap_or(clean.as_str())),
    |rest| (-1_i128, rest),
  );
  let rest = rest.strip_suffix('n').unwrap_or(rest);
  let mut radix = 10_u32;
  let mut digits = rest;
  for (prefix, base) in [
    ("0x", 16),
    ("0X", 16),
    ("0b", 2),
    ("0B", 2),
    ("0o", 8),
    ("0O", 8),
  ] {
    if let Some(stripped) = rest.strip_prefix(prefix) {
      radix = base;
      digits = stripped;
      break;
    }
  }
  i128::from_str_radix(digits, radix)
    .ok()
    .map(|value| sign * value)
}

/// The literal key of a number literal as written.
fn lit_key_number(text: &str) -> LitKey {
  let clean: String = text.chars().filter(|ch| *ch != '_').collect();
  if let Some(big) = clean.strip_suffix('n') {
    return LitKey::BigInt(big.to_owned());
  }
  if let Some(value) = parse_int_literal(&clean) {
    return LitKey::Int(value);
  }
  clean.parse::<f64>().map_or_else(
    |_| LitKey::Range(clean.clone()),
    |value| {
      let canonical = if value == 0.0 { 0.0 } else { value };
      LitKey::Float(canonical.to_bits())
    },
  )
}

/// The literal key of a literal *type's* text (`'left'`, `200`,
/// `true` as written in an annotation).
fn lit_key_from_type_text(text: &str) -> LitKey {
  let text = text.trim();
  if let Some(inner) = text
    .strip_prefix('\'')
    .and_then(|rest| rest.strip_suffix('\''))
    .or_else(|| {
      text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    })
  {
    return LitKey::Str(unescape_string_literal(inner));
  }
  match text {
    "true" => LitKey::Bool(true),
    "false" => LitKey::Bool(false),
    _ => lit_key_number(text),
  }
}

/// Decodes the escapes of a quoted literal's inner text (the
/// common JavaScript escapes; an unknown escape keeps its char).
fn unescape_string_literal(inner: &str) -> String {
  let mut out = String::new();
  let mut chars = inner.chars();
  while let Some(ch) = chars.next() {
    if ch != '\\' {
      out.push(ch);
      continue;
    }
    match chars.next() {
      Some('n') => out.push('\n'),
      Some('r') => out.push('\r'),
      Some('t') => out.push('\t'),
      Some('0') => out.push('\0'),
      Some('u') => {
        // `\u{…}` (and a `\uXXXX` fallback keeps the `u`).
        let mut hex = String::new();
        let mut braced = false;
        let mut peekable = chars.clone();
        if peekable.next() == Some('{') {
          braced = true;
          chars.next();
          for escaped in chars.by_ref() {
            if escaped == '}' {
              break;
            }
            hex.push(escaped);
          }
        }
        let _ = braced;
        match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
          Some(decoded) => out.push(decoded),
          None => out.push('u'),
        }
      },
      Some(other) => out.push(other),
      None => out.push('\\'),
    }
  }
  out
}

/// Whether a normalized pattern contains a test the exhaustiveness
/// analysis could not read against its subject type.
fn pat_contains_opaque(pat: &Pat) -> bool {
  match pat {
    Pat::Opaque | Pat::Never => true,
    Pat::Wildcard | Pat::Lit(_) => false,
    Pat::Or(alternatives) => alternatives.iter().any(pat_contains_opaque),
    Pat::Array(ap) =>
      ap.prefix
        .iter()
        .chain(ap.suffix.iter())
        .any(pat_contains_opaque)
        || pat_contains_opaque(&ap.middle),
    Pat::Ctor(ctor) => ctor.args.iter().any(pat_contains_opaque),
  }
}

/// Renders a pattern (a witness) in togi syntax for diagnostics:
/// `_`, literals, `Rect { .. }`, `Some(_)`, `[_, ..]`, …
fn print_pat(pat: &Pat) -> String {
  match pat {
    Pat::Wildcard | Pat::Opaque | Pat::Never => "_".to_owned(),
    Pat::Lit(key) => print_lit_key(key),
    Pat::Or(alternatives) => alternatives
      .iter()
      .map(print_pat)
      .collect::<Vec<_>>()
      .join(" | "),
    Pat::Array(ap) => {
      let mut parts: Vec<String> = ap.prefix.iter().map(print_pat).collect();
      if ap.exact.is_none() {
        parts.push("..".to_owned());
      }
      parts.extend(ap.suffix.iter().map(print_pat));
      format!("[{}]", parts.join(", "))
    },
    Pat::Ctor(ctor) => print_ctor(ctor),
  }
}

fn print_lit_key(key: &LitKey) -> String {
  match key {
    LitKey::Str(value) => format!(
      "'{}'",
      value
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
        .replace('\0', "\\0")
    ),
    LitKey::Bool(value) => value.to_string(),
    LitKey::Int(value) => value.to_string(),
    LitKey::Float(bits) => {
      let value = f64::from_bits(*bits);
      if value.is_nan() {
        "Number::NaN".to_owned()
      } else if value == f64::INFINITY {
        "Number::Infinity".to_owned()
      } else if value == f64::NEG_INFINITY {
        "-Number::Infinity".to_owned()
      } else {
        format!("{value}")
      }
    },
    LitKey::BigInt(text) => format!("{text}n"),
    LitKey::Range(text) => text.clone(),
  }
}

fn print_ctor(ctor: &CtorPat) -> String {
  match &ctor.id {
    CtorId::Bool(value) => value.to_string(),
    CtorId::Unit => "()".to_owned(),
    CtorId::Lit(key) => print_lit_key(key),
    CtorId::Core(name) =>
      if ctor.args.is_empty() {
        name.clone()
      } else {
        format!("{}({})", name, print_pat(&ctor.args[0]))
      },
    CtorId::Variant(_, name) => print_named_ctor(name, ctor),
    CtorId::Struct(decl) => print_named_ctor(&decl.name, ctor),
    CtorId::Tuple => {
      let parts: Vec<String> = ctor.args.iter().map(print_pat).collect();
      if parts.len() == 1 {
        format!("({},)", parts[0])
      } else {
        format!("({})", parts.join(", "))
      }
    },
    CtorId::Record => {
      if ctor.args.iter().all(|arg| matches!(arg, Pat::Wildcard)) {
        return "_".to_owned();
      }
      let mut parts: Vec<String> = Vec::new();
      for (index, arg) in ctor.args.iter().enumerate() {
        let name = ctor
          .arg_names
          .get(index)
          .and_then(|name| name.as_ref())
          .map_or("…", String::as_str);
        if matches!(arg, Pat::Wildcard) {
          continue;
        }
        parts.push(format!("{name}: {}", print_pat(arg)));
      }
      parts.push("..".to_owned());
      format!("{{ {} }}", parts.join(", "))
    },
    CtorId::ArrayExact(_) => {
      let parts: Vec<String> = ctor.args.iter().map(print_pat).collect();
      format!("[{}]", parts.join(", "))
    },
    CtorId::ArrayInterval { lo, .. } =>
      if *lo == 0 {
        "_".to_owned()
      } else {
        let mut parts: Vec<String> = (0 .. *lo).map(|_| "_".to_owned()).collect();
        parts.push("..".to_owned());
        format!("[{}]", parts.join(", "))
      },
  }
}

/// Prints a variant/struct witness: `Name`, `Name(..)` for a single
/// unnamed field, or `Name { … }` with named fields (and a trailing
/// `..` for multi-field constructors, ADR-0021).
fn print_named_ctor(name: &str, ctor: &CtorPat) -> String {
  if ctor.args.is_empty() {
    return name.to_owned();
  }
  let named = ctor.arg_names.iter().any(Option::is_some);
  if ctor.args.iter().all(|arg| matches!(arg, Pat::Wildcard)) {
    return if named {
      format!("{name} {{ .. }}")
    } else {
      format!("{name}(..)")
    };
  }
  let multi = ctor.args.len() > 1;
  let mut parts: Vec<String> = Vec::new();
  for (index, arg) in ctor.args.iter().enumerate() {
    let field_name = ctor.arg_names.get(index).and_then(|field| field.as_ref());
    if multi && matches!(arg, Pat::Wildcard) {
      continue;
    }
    parts.push(match field_name {
      Some(field) if named => format!("{field}: {}", print_pat(arg)),
      _ => print_pat(arg),
    });
  }
  if multi
    && ctor
      .args
      .last()
      .is_some_and(|arg| matches!(arg, Pat::Wildcard))
  {
    parts.push("..".to_owned());
  }
  if named {
    format!("{name} {{ {} }}", parts.join(", "))
  } else {
    format!("{name}({})", parts.join(", "))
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
  fn derive_eq_allows_equality_and_structural_compare() {
    // `#[derive(Eq)]` admits `==` on the type (ADR-0009).
    let diagnostics = check(
      "#[derive(Eq)]\nstruct User { id: Int, name: String }\n\
       fn same(a: User, b: User) -> Bool = a == b\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // Without the derive, `==` on a nominal type is an error.
    let diagnostics = check(
      "struct User { id: Int, name: String }\n\
       fn same(a: User, b: User) -> Bool = a == b\n",
    );
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("requires `#[derive(Eq)]`")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn nested_unknown_equality() {
    // Bare `None` has type `Unknown`; nested inside `Option`/`Result`
    // it must still compare against a concrete payload type.
    for text in [
      "fn f() -> Bool = Some(None) == Some(None)\n",
      "fn f() -> Bool = Ok(None) == Ok(None)\n",
      "fn f() -> Bool = Some(Some(3)) == Some(None)\n",
      "fn f() -> Bool = [None, Some(1)] == [None, Some(1)]\n",
      "fn f() -> Bool = Some([1]) == Some([1])\n",
      "fn f() -> Bool = (1, 'a') == (1, 'a')\n",
    ] {
      let diagnostics = check(text);
      assert!(diagnostics.is_empty(), "{text}: {diagnostics:?}");
    }
    // Genuinely different shapes still mismatch.
    let diagnostics = check("fn f() -> Bool = Some(1) == Some('a')\n");
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/type-mismatch")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn derive_encode_decode_inspect_signatures() {
    // `encode: fn(Type) -> Unknown`, `decode: fn(Unknown) ->
    // Result<Type, String>`, `inspect: fn(Type) -> String` (pure).
    let diagnostics = check(
      "#[derive(Eq, Inspect, Decode, Encode)]\nstruct User { id: Int, name: String }\n\
       fn roundTrip(u: User) -> String with Js {\n\
         let raw: Unknown = User::encode(u)\n\
         let text: String = User::inspect(u)\n\
         match User::decode(raw) {\n\
           Ok(decoded) => text\n\
           Err(error) => error\n\
         }\n\
       }\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // A derived function its type does not derive is no method.
    let diagnostics =
      check("struct User { id: Int }\nfn f(u: User) -> Unknown = User::encode(u)\n");
    assert!(
      diagnostics.iter().any(|d| d.contains("paths with ::")),
      "{diagnostics:?}"
    );
    // An unknown derive name is a diagnostic of its own.
    let diagnostics = check("#[derive(Frobnicate)]\nstruct User { id: Int }\n");
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/unknown-derive")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn decode_builtin_decodes_inline_types() {
    // A record type decodes inline from an `Extern` boundary value.
    let diagnostics = check(
      "fn parse(raw: String) -> Result<{ id: Int, name: String }, String> =\n\
         decode::<{ id: Int, name: String }>(JSON.parse(raw))\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // Exactly one raw argument: `Unknown` itself accepts any value.
    let diagnostics =
      check("fn parse(raw: Unknown) -> Result<Int, String> = decode::<Int>(raw, raw)\n");
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/type-mismatch") && d.contains("expected 1 arguments")),
      "{diagnostics:?}"
    );
    // Unsupported shapes are rejected like a derived codec's fields.
    for text in [
      "fn parse(raw: Unknown) -> Result<Extern, String> = decode::<Extern>(raw)\n",
      "fn parse(raw: Unknown) -> Result<Map<Int, String>, String> =\n\
         decode::<Map<Int, String>>(raw)\n",
      "fn parse(raw: Unknown) -> Result<fn(Int) -> Int, String> =\n\
         decode::<fn(Int) -> Int>(raw)\n",
    ] {
      let diagnostics = check(text);
      assert!(
        diagnostics
          .iter()
          .any(|d| d.contains("togi/unsupported-derive")),
        "{text}: {diagnostics:?}"
      );
    }
    // A user-defined `decode` shadows the built-in: the turbofish is
    // the user's generic parameter, so `Extern` is not rejected.
    let diagnostics = check(
      "fn decode<T>(value: Unknown) -> Result<T, String> = Err('no')\n\
       fn parse(raw: Unknown) -> Result<Unknown, String> = decode::<Extern>(raw)\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
  }

  #[test]
  fn jsx_component_props_are_type_checked() {
    fn check_tgx(source: &str) -> Vec<String> {
      let db = Database::default();
      let file = SourceFile::new(&db, "m.tgx".to_owned(), source.to_owned(), FileKind::Tgx);
      let package = Package::new(&db, String::new(), vec![file]);
      module_diagnostics(&db, package, file)
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.code(), diagnostic.message()))
        .collect()
    }
    let badge = "\
export struct Props { title: String, count: Int }\n\
export fn Badge({ title, count }: Props) -> Jsx = <span>{title}</span>\n";
    // Correct props (struct parameter) pass.
    let diagnostics = check_tgx(&format!(
      "{badge}export fn App() -> Jsx = <Badge title=\"hi\" count={{1}} />\n"
    ));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // A wrong-typed prop is a type mismatch.
    let diagnostics = check_tgx(&format!(
      "{badge}export fn App() -> Jsx = <Badge title={{123}} count={{1}} />\n"
    ));
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/type-mismatch") && d.contains("String") && d.contains("Int")),
      "{diagnostics:?}"
    );
    // A missing required prop is diagnosed.
    let diagnostics = check_tgx(&format!(
      "{badge}export fn App() -> Jsx = <Badge title=\"hi\" />\n"
    ));
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/no-field") && d.contains("missing required prop `count`")),
      "{diagnostics:?}"
    );
    // An unknown prop is diagnosed.
    let diagnostics = check_tgx(&format!(
      "{badge}export fn App() -> Jsx = <Badge title=\"hi\" count={{1}} extra={{2}} />\n"
    ));
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/no-field") && d.contains("has no prop `extra`")),
      "{diagnostics:?}"
    );
    // `key` is not a prop and never diagnosed.
    let diagnostics = check_tgx(&format!(
      "{badge}export fn App() -> Jsx = <Badge title=\"hi\" count={{1}} key=\"b\" />\n"
    ));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // Individual parameters are props by name.
    let chip = "export fn Chip(title: String) -> Jsx = <span>{title}</span>\n";
    let diagnostics = check_tgx(&format!(
      "{chip}export fn App() -> Jsx = <Chip title=\"hi\" />\n"
    ));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let diagnostics = check_tgx(&format!(
      "{chip}export fn App() -> Jsx = <Chip title={{1}} />\n"
    ));
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/type-mismatch")),
      "{diagnostics:?}"
    );
    // A record parameter's fields are the props.
    let tag = "export fn Tag(props: { label: String }) -> Jsx = <span>{props.label}</span>\n";
    let diagnostics = check_tgx(&format!(
      "{tag}export fn App() -> Jsx = <Tag label={{2}} />\n"
    ));
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/type-mismatch") && d.contains("String") && d.contains("Int")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn inspect_builtin_takes_any_value_and_a_string() {
    let diagnostics = check("#[test]\nfn t() {\n  inspect(42, '42')\n  inspect('x', 'x')\n}\n");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // The expected string must be a String.
    let diagnostics = check("#[test]\nfn t() {\n  inspect(42, 42)\n}\n");
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/type-mismatch")),
      "{diagnostics:?}"
    );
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
  fn pipe_placeholder_segment_infers_the_left_type() {
    // `parts.filter(…) |> _.map(…)`: the lifted segment's parameter
    // must be the filtered array's type before its body is checked,
    // or `.map` on the unconstrained parameter defaults to
    // `Option::map`.
    let diagnostics = check(
      "enum ContentPart { Text(String), Summary { text: String, kind: String } }\n\
       fn extractSummary(parts: Array<ContentPart>) -> Array<String> {\n\
         parts\n\
           .filter(part => match part { Summary { text, kind } => true, Text(_) => false })\n\
           |> _.map(part => match part { Summary { text, kind } => text, Text(_) => '' })\n\
       }\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
  }

  #[test]
  fn pipe_arrow_segment_infers_the_left_type() {
    let diagnostics = check(
      "enum ContentPart { Text(String), Summary { text: String, kind: String } }\n\
       fn extractSummary(parts: Array<ContentPart>) -> Array<String> {\n\
         parts\n\
           |> x => x.map(part => match part { Summary { text, kind } => text, Text(_) => '' })\n\
       }\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
  }

  #[test]
  fn directly_called_closure_infers_its_argument_type() {
    let diagnostics = check("let ys: Array<Int> = (xs => xs.map(n => n + 1))([1, 2])\n");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // The inference must not merely silence mismatches.
    let diagnostics = check("let ys: Array<String> = (xs => xs.map(n => n + 1))([1, 2])\n");
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/type-mismatch")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn nested_capture_in_an_inner_call_names_the_trap_and_the_fix() {
    // `_.price` lifts at `addTax`, not at the outer `map`: the error
    // must say so and point at the arrow/composition spellings.
    let diagnostics = check(
      "struct Item { name: String, price: Number }\n\
       fn addTax(rate: Number, price: Number) -> Number = price + price * rate\n\
       let items = [Item { name: 'pen', price: 10 }]\n\
       let taxes = items.map(addTax(0.2, _.price))\n",
    );
    assert!(
      diagnostics.iter().any(|d| d.contains(
        "lifts only the \
           innermost call argument"
      ) && d.contains("x => f(..., x.field)")
        && d.contains("_.field >> f(..., _)")),
      "{diagnostics:?}"
    );
    // Both spellings the hint names do type-check.
    let diagnostics = check(
      "struct Item { name: String, price: Number }\n\
       fn addTax(rate: Number, price: Number) -> Number = price + price * rate\n\
       let items = [Item { name: 'pen', price: 10 }]\n\
       let a = items.map(_.price >> addTax(0.2, _))\n\
       let b = items.map(item => addTax(0.2, item.price))\n",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
  }

  /// Applies a diagnostic's (first) fix to `source`, returning the
  /// edited text.
  fn apply_fix(source: &str, diagnostics: &[togi_db::Diagnostic], code: &str) -> String {
    let diagnostic = diagnostics
      .iter()
      .find(|diagnostic| diagnostic.code() == code)
      .unwrap_or_else(|| panic!("no {code} diagnostic in {diagnostics:?}"));
    let fix = diagnostic
      .fixes()
      .first()
      .unwrap_or_else(|| panic!("{code} diagnostic carries no fix: {diagnostic:?}"));
    let mut edited = source.to_owned();
    for edit in fix.edits.iter().rev() {
      let start = u32::from(edit.range.start()) as usize;
      let end = u32::from(edit.range.end()) as usize;
      edited.replace_range(start .. end, &edit.replacement);
    }
    edited
  }

  fn diagnostics_of(source: &str) -> Vec<togi_db::Diagnostic> {
    let db = Database::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    module_diagnostics(&db, package, file)
  }

  #[test]
  fn missing_annotation_fix_inserts_the_inferred_parameter_type() {
    let source = "fn add(a: Int, b) -> Int = a + b\n";
    let diagnostics = diagnostics_of(source);
    let edited = apply_fix(source, &diagnostics, "togi/missing-annotation");
    assert_eq!(edited, "fn add(a: Int, b: Int) -> Int = a + b\n");
    let after = diagnostics_of(&edited);
    assert!(
      after.is_empty(),
      "after the fix the program must type-check: {after:?}"
    );
  }

  #[test]
  fn missing_return_type_fix_inserts_the_inferred_return_type() {
    let source = "export fn greet(name: String) = 'hi {name}'\n";
    let diagnostics = diagnostics_of(source);
    let edited = apply_fix(source, &diagnostics, "togi/missing-return-type");
    assert_eq!(
      edited,
      "export fn greet(name: String) -> String = 'hi {name}'\n"
    );
    let after = diagnostics_of(&edited);
    assert!(
      after.is_empty(),
      "after the fix the program must type-check: {after:?}"
    );
  }

  #[test]
  fn inferred_return_type_propagates_through_private_calls() {
    // `inner`/`outer` have no return annotations: the mismatch at the
    // top-level `let` is only visible if `outer`'s inferred return
    // type reaches the caller (ticket 02's SCC propagation).
    let diagnostics = check(
      "fn inner(x: Int) = x + 1\n\nfn outer(y: Int) = inner(y) * 2\n\nlet z: String = outer(1)\n",
    );
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/type-mismatch") && d.contains("String") && d.contains("Int")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn recursive_private_function_without_return_type_is_an_error() {
    let diagnostics = check("fn f(n: Int) = if n <= 0 { 0 } else { f(n - 1) }\n");
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/recursive-inference")),
      "{diagnostics:?}"
    );
    // With an annotation the same recursion is fine.
    let diagnostics = check("fn f(n: Int) -> Int = if n <= 0 { 0 } else { f(n - 1) }\n");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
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
  fn non_exhaustive_match_lists_missing_variants() {
    let diagnostics = check(
      "enum Shape {\n  Circle { radius: Number },\n  Rect { width: Number, height: Number },\n  Empty,\n}\n\nfn area(shape: Shape) -> Number = match shape {\n  Circle { radius } => radius\n}\n",
    );
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/non-exhaustive-match")
          && d.contains("`Rect { .. }`")
          && d.contains("`Empty`")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn wrong_argument_names_the_parameter() {
    let diagnostics =
      check("fn greet(name: String) -> String = 'hi {name}'\n\nconsole.log(greet(42))\n");
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/type-mismatch")
        && d.contains("expected String, found Int")
        && d.contains("parameter `name` of `greet`")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn missing_and_unknown_fields_are_named() {
    // A constructor call omitting a required field: the error
    // names the field and shows the full construction.
    let diagnostics =
      check("struct User { name: String, age: Int }\n\nlet user = User { name: 'Ada' }\n");
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/no-field")
        && d.contains("missing field `age`")
        && d.contains("User { name: …, age: … }")),
      "{diagnostics:?}"
    );
    // A record literal missing a declared field.
    let diagnostics = check(
      "fn greet(user: { name: String, age: Int }) -> String = user.name\n\nlet x = greet({ name: 'Ada' })\n",
    );
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/no-field") && d.contains("missing field `age`")),
      "{diagnostics:?}"
    );
    // A misspelled field access names the fields that exist
    // (and suggests the intended one when it is close).
    let diagnostics = check(
      "struct User { name: String, age: Int }\n\nlet user = User { name: 'Ada', age: 36 }\nconsole.log(user.naem)\n",
    );
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/no-field")
        && d.contains("has no field `naem`")
        && d.contains("its fields are `name`, `age`")),
      "{diagnostics:?}"
    );
    let diagnostics = check(
      "struct User { name: String, age: Int }\n\nlet user = User { name: 'Ada', age: 36 }\nconsole.log(user.nam)\n",
    );
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/no-field")
        && d.contains("has no field `nam`")
        && d.contains("did you mean `name`")),
      "{diagnostics:?}"
    );
  }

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

  #[test]
  fn guarded_arm_does_not_cover_and_unknown_needs_a_catch_all() {
    // A guarded arm never counts towards coverage: `true` is still
    // missing here.
    let diagnostics = check(
      "fn f(flag: Bool) -> String = match flag {\n  v if v == true => 'on'\n  false => 'off'\n}\n",
    );
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/non-exhaustive-match") && d.contains("`true`")),
      "{diagnostics:?}"
    );
    // An `Unknown` subject needs a catch-all arm (`_`).
    let diagnostics = check(
      "fn f(value: Unknown) -> String = match value {\n  Ok(v) => 'ok'\n  Err(e) => 'err'\n}\n",
    );
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/non-exhaustive-match") && d.contains("`_`")),
      "{diagnostics:?}"
    );
    let diagnostics =
      check("fn f(value: Unknown) -> String = match value {\n  Ok(v) => 'ok'\n  _ => 'other'\n}\n");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
  }

  #[test]
  fn unreachable_arm_is_a_warning() {
    let diagnostics = diagnostics_of(
      "fn f(flag: Bool) -> String = match flag {\n  true => 'on'\n  false => 'off'\n  _ => 'other'\n}\n",
    );
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code(), "togi/unreachable-arm");
    assert!(diagnostics[0].is_warning(), "{diagnostics:?}");
  }

  #[test]
  fn shared_variant_names_resolve_by_expected_type() {
    let source = "enum Shape {\n  Circle { radius: Number },\n}\n\nenum Coin {\n  Circle { label: String },\n}\n\nfn takeShape(shape: Shape) -> Shape = shape\n\nfn takeCoin(coin: Coin) -> Coin = coin\n\nlet a = takeShape(Circle { radius: 1 })\n\nlet b = takeCoin(Circle { label: 'x' })\n";
    let diagnostics = check(source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // Without an expected type the same name is ambiguous.
    let diagnostics = check(
      "enum Shape {\n  Circle { radius: Number },\n}\n\nenum Coin {\n  Circle { label: String },\n}\n\nconsole.log(Circle { radius: 1 })\n",
    );
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/ambiguous-variant")),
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

  #[test]
  fn iterator_members_return_extern_not_array() {
    // `Array`/`Set` `keys`/`values`/`entries` return JavaScript
    // iterators at runtime, so they must not be typed `Array<…>`
    // (the `Map` precedent): honestly `Extern`.
    let source = "\
let xs = [1, 2]\n\
let ks = xs.keys()\n\
let vs = xs.values()\n\
let es = xs.entries()\n\
let seen: Set<Int> = Set::new()\n\
let sk = seen.keys()\n\
let sv = seen.values()\n\
let se = seen.entries()\n";
    let db = Database::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    let dump = dump_types(&db, package, file);
    for name in ["ks", "vs", "es", "sk", "sv", "se"] {
      assert!(
        dump.contains(&format!("let {name}: Extern")),
        "{name} must be Extern (a JS iterator), got:\n{dump}"
      );
      assert!(
        !dump.contains(&format!("let {name}: Array")),
        "{name} must not be typed Array, got:\n{dump}"
      );
    }
  }

  #[test]
  fn native_collection_members_type_without_extern() {
    // The expanded `Array`/`String`/`Map`/`Set` member table, the
    // `Map::new()`/`Set::new()` constructors (turbofish included),
    // `new Map()`/`new Set()`, and ranges as values: none of these
    // may leak `Extern` (which would also perform a spurious `Js`).
    let source = r"
fn collections(xs: Array<Int>, words: Array<Array<Int>>, text: String) -> String {
  let a = xs.flatMap(x => [x, x])
  let b = words.flat()
  let c = xs.findIndex(x => x > 2)
  let d = xs.findLast(x => x > 2)
  let e = xs.reduce((acc, x) => acc + x, 0)
  let f = xs.reduceRight((acc, x) => acc + x, 0)
  let g = xs.slice(1)
  let h = xs.slice()
  let i = xs.join()
  let j = xs.some(x => x > 0)
  let k = xs.every(x => x > 0)
  let l = xs.sort((p, q) => p - q)
  let m = xs.sort()
  let n = xs.toSorted((p, q) => p - q)
  let o = xs.concat([9])
  let p = xs.includes(2)
  let q = xs.indexOf(2)
  let r = xs.reverse()
  let s = xs.toReversed()
  let t = xs.at(0)
  let u = text.replaceAll('a', 'A')
  let v = text.replace('a', 'A')
  let w = text.trimStart()
  let x1 = text.trimEnd()
  let x2 = text.repeat(2)
  let x3 = text.substring(0, 2)
  let x4 = text.slice(1)
  let x5 = text.charAt(0)
  let x6 = text.charCodeAt(0)
  let x7 = text.split(',')
  let x8 = text.startsWith('a')
  let x9 = text.endsWith('a')
  let x10 = text.includes('a')
  let x11 = text.indexOf('a')
  let x12 = text.toLowerCase()
  let x13 = text.toUpperCase()
  let x14 = text.padStart(5, '0')
  let x15 = text.padEnd(5, '0')
  '{a.length} {b.length} {c} {d.unwrapOr(0)} {e} {f} {g.length} {h.length} {i} {j} {k} {l.length} {m.length} {n.length} {o.length} {p} {q} {r.length} {s.length} {t.unwrapOr(0)} {u} {v} {w} {x1} {x2} {x3} {x4} {x5} {x6} {x7.length} {x8} {x9} {x10} {x11} {x12} {x13} {x14} {x15}'
}

fn maps() -> String {
  let counts: Map<String, Int> = Map::new()
  counts.set('a', 1)
  let hasA = counts.has('a')
  let size1 = counts.size
  let gone = counts.delete('a')
  counts.clear()
  let seen: Set<String> = Set::new()
  seen.add('x')
  let hasX = seen.has('x')
  let size2 = seen.size
  let gone2 = seen.delete('x')
  seen.clear()
  let turbo: Map<String, Int> = Map::new::<String, Int>()
  turbo.set('x', 2)
  let turboSet: Set<Int> = Set::new::<Int>()
  turboSet.add(3)
  let freshMap = new Map()
  freshMap.set(1, 'one')
  let freshSet = new Set()
  freshSet.add('y')
  '{hasA} {size1} {gone} {counts.size} {hasX} {size2} {gone2} {seen.size} {turbo.get('x').unwrapOr(0)} {turboSet.has(3)} {freshMap.get(1).unwrapOr('?')} {freshSet.has('y')}'
}

fn ranges(n: Int) -> Array<Int> {
  let asc = 0..n
  let inc = (1..=n).filter(x => x % 2 == 0)
  let total = asc.reduce((acc, x) => acc + x, 0)
  let piped = (0..3) |> xs => xs.map(x => x + total)
  if (5..2).length == 0 { piped } else { inc }
}
";
    let diagnostics = check(source);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let db = Database::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    let dump = dump_types(&db, package, file);
    assert!(!dump.contains("Extern"), "{dump}");
    assert!(dump.contains("let freshMap: Map<Int, String>"), "{dump}");
    assert!(dump.contains("let asc: Array<Int>"), "{dump}");
    assert!(dump.contains("let l: Array<Int>"), "{dump}");
    assert!(dump.contains("let b: Array<Int>"), "{dump}");
  }

  #[test]
  fn range_value_needs_int_bounds() {
    let diagnostics = check("let r = 'a'..3\n");
    assert!(
      diagnostics.iter().any(|d| d.contains("togi/int-expected")),
      "{diagnostics:?}"
    );
  }

  #[test]
  fn builtin_new_turbofish_arity_is_checked() {
    let diagnostics = check("let m: Map<String, Int> = Map::new::<String>()\n");
    assert!(
      diagnostics
        .iter()
        .any(|d| d.contains("togi/type-mismatch") && d.contains("expected 2 type arguments")),
      "{diagnostics:?}"
    );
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

  #[test]
  fn private_body_edit_with_unchanged_return_reruns_no_other_body() {
    // `outer` sees `inner`'s inferred return type through
    // `fn_return_type`; editing `inner`'s body without changing that
    // type must not re-run `outer`'s inference (ticket 02).
    let source = "fn inner(x: Int) = x + 1\n\nfn outer(y: Int) -> Int = inner(y) * 2\n";
    let mut db = EventDatabase::default();
    let file = SourceFile::new(&db, "m.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    let tree = togi_hir::module_item_tree(&db, file);
    let inner = tree.items[0].id();
    let outer = tree.items[1].id();
    let _ = infer_body(&db, package, file, inner);
    let _ = infer_body(&db, package, file, outer);

    db.clear_log();
    file
      .set_text(&mut db)
      .to("fn inner(x: Int) = x + 2\n\nfn outer(y: Int) -> Int = inner(y) * 2\n".to_owned());

    let _ = infer_body(&db, package, file, outer);
    let executed = db.will_execute();
    let infer_executions = executed
      .iter()
      .filter(|entry| entry.contains("infer_body"))
      .count();
    assert_eq!(
      infer_executions, 1,
      "only inner's body should re-run after its edit (outer's inferred input is unchanged): \
       {executed:?}"
    );
  }
}

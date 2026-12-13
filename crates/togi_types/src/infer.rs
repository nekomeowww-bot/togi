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
//! `togi/recursive-inference`. Everything owned by later tickets stays
//! deliberately permissive this round: `?` by type and its return-type
//! check, match exhaustiveness, `Option`/`Result` methods, methods on
//! nominal types, and nested `None` are stopgaps in HIR/codegen (03–05).
//! An unhandled shape synthesizes `Extern` or a fresh variable, so the
//! stopgap code keeps compiling exactly as before. `Extern` is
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
  Db,
  Diagnostic,
  EXCESS_FIELD_CODE,
  INT_EXPECTED_CODE,
  MISSING_ANNOTATION_CODE,
  MISSING_RETURN_TYPE_CODE,
  Package,
  RECURSIVE_INFERENCE_CODE,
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
use togi_syntax::{Fix, TextEdit, TextRange, TextSize};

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
  /// The pruned type of every declared parameter, in declaration order
  /// (the annotation when written, else the type the body determines);
  /// empty for non-function items. Feeds the `togi/missing-annotation`
  /// fix.
  pub param_types: Vec<Type>,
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
        targets
          .entry(fn_item.name.clone())
          .or_insert_with(|| fn_item.id.index());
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
  if !bound.contains(name)
    && let Some(index) = targets.get(name)
  {
    edges.insert(*index);
  }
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
  for statement in statements {
    match statement {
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
    Expr::Closure { .. } | Expr::Block { .. } | Expr::If { .. } | Expr::Match { .. }
  ) {
    walk_scoped_expr(body, expr, bound, targets, edges, depth);
    return;
  }
  match expr {
    Expr::Name(name) => note_reference(name, bound, targets, edges),
    Expr::Path(segments) =>
      if let Some(first) = segments.first() {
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
    // Closure/Block/If/Match were handled by walk_scoped_expr above.
    Expr::Closure { .. }
    | Expr::Block { .. }
    | Expr::If { .. }
    | Expr::Match { .. }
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
    let param_vars = if is_function {
      self.seed_function_params()
    } else {
      Vec::new()
    };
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
    let param_types = param_vars.iter().map(|ty| self.prune(ty)).collect();
    BodyTypes {
      expr_types,
      pattern_types,
      bindings,
      return_type,
      param_types,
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
        // Parameters are contravariant: a found function must accept
        // every argument the expected type promises to pass, and may
        // declare fewer parameters than the expected type has (the
        // rest are ignored, as in TypeScript — `xs.map(UserId)`).
        let (ep, er, fp, fr) = (ep.clone(), er.clone(), fp.clone(), fr.clone());
        fp.len() <= ep.len()
          && fp
            .iter()
            .zip(ep.iter())
            .all(|(f, e)| self.assignable(&f.clone(), &e.clone()))
          && self.assignable(&er, &fr)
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
    given_args: Option<&[Type]>,
  ) -> Type {
    let sig = sig.clone();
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
    Type::function(params, ret)
  }

  /// The type of a same-module function used as a value: its annotated
  /// signature, or — when the return type is unannotated and the
  /// function is not in a recursive cycle — the inferred return type
  /// from [`fn_return_type`]. An inferred return with undetermined
  /// parts (`Unknown` after pruning) falls back to a fresh variable,
  /// as before SCC propagation existed.
  fn module_fn_type(&mut self, item: ItemId) -> Type {
    let sig = item_signature(self.db, self.package, self.file, item);
    if sig.return_type.is_some() || self.in_same_cyclic_scc(item) {
      return self.instantiate_signature(&sig, None, None);
    }
    match fn_return_type(self.db, self.package, self.file, item) {
      Some(ret) if !contains_unknown(&ret) => self.instantiate_signature(&sig, Some(&ret), None),
      _ => self.instantiate_signature(&sig, None, None),
    }
  }

  fn signature_function_type(&mut self, sig: &crate::signatures::FnSignature) -> Type {
    self.instantiate_signature(sig, None, None)
  }

  /// The signature of the imported function `name` refers to (traced
  /// to its origin declaration).
  fn imported_signature(&self, name: &str) -> Option<crate::signatures::FnSignature> {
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
          {
            return Some(item_signature(
              self.db,
              self.package,
              origin_file,
              fn_item.id,
            ));
          }
        }
        return None;
      }
    }
    None
  }

  fn import_binding_type(&mut self, name: &str) -> Option<Type> {
    if let Some(sig) = self.imported_signature(name) {
      return Some(self.signature_function_type(&sig));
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
        let result = self.infer_pipe(*left, *right);
        (result, false)
      },
      Expr::New { callee, args } => (self.infer_new(*callee, args), true),
      Expr::Match { subject, arms } => self.infer_match(*subject, arms, expected),
      Expr::Call {
        callee,
        args,
        type_args,
      } => {
        let result = self.infer_call(id, *callee, args, type_args);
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
        (self.propagate_result(&operand), false)
      },
      // ADR-0013: anything thrown becomes the `Unknown` error slot.
      Expr::Try(inner) => {
        let operand = self.infer(*inner, None);
        (Type::result(operand, Type::unknown()), false)
      },
      Expr::Await(inner) => {
        let operand = self.infer(*inner, None);
        (self.await_result(&operand), false)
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
        (self.member_result(&object_ty, name), false)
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
        "trim" | "toUpperCase" | "toLowerCase" => function(Vec::new(), Type::string()),
        "startsWith" | "endsWith" | "includes" => function(vec![Type::string()], Type::bool_()),
        "indexOf" => function(vec![Type::string()], Type::int()),
        "replace" => function(vec![Type::string(), Type::string()], Type::string()),
        "padStart" => function(vec![Type::int(), Type::string()], Type::string()),
        "slice" => function(vec![Type::int(), Type::int()], Type::string()),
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
          "keys" => function(Vec::new(), Type::array(key)),
          "values" => function(Vec::new(), Type::array(value)),
          "entries" => function(Vec::new(), Type::array(Type::tuple(vec![key, value]))),
          _ => None,
        }
      },
      TypeData::Set(elem) => {
        let elem = (*elem).clone();
        match name {
          "has" | "delete" => function(vec![elem], Type::bool_()),
          "keys" | "values" => function(Vec::new(), Type::array(elem)),
          "entries" => function(
            Vec::new(),
            Type::array(Type::tuple(vec![elem.clone(), elem])),
          ),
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
    let pred = Type::function(
      vec![elem.clone(), Type::int(), array_ty.clone()],
      Type::bool_(),
    );
    match name {
      "map" => {
        let out = self.fresh();
        function(
          vec![Type::function(
            vec![elem, Type::int(), array_ty],
            out.clone(),
          )],
          Type::array(out),
        )
      },
      "filter" => function(vec![pred], array_ty),
      "find" => function(vec![pred], Type::option(elem)),
      "some" | "every" => function(vec![pred], Type::bool_()),
      "forEach" => {
        let out = self.fresh();
        function(
          vec![Type::function(vec![elem, Type::int(), array_ty], out)],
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
      "reduce" => {
        let acc = self.fresh();
        function(
          vec![
            Type::function(vec![acc.clone(), elem, Type::int(), array_ty], acc.clone()),
            acc.clone(),
          ],
          acc,
        )
      },
      "entries" => function(
        Vec::new(),
        Type::array(Type::tuple(vec![Type::int(), elem])),
      ),
      "keys" => function(Vec::new(), Type::array(Type::int())),
      "values" | "toSorted" | "toReversed" => function(Vec::new(), array_ty),
      _ => None,
    }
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

  /// For a nominal struct type: its name and the constructor-call
  /// spelling (`User(name: …, age: …)`) used in diagnostics. `None`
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
    Some((name.clone(), format!("{name}({})", parts.join(", "))))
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
    let record_ty = Type::record(lowered);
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
    if let Some(Expr::Call {
      callee,
      args,
      type_args,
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
      return self.apply_call(right, callee, &arg_refs, &type_args);
    }
    let arg_refs = [ArgRef {
      expr: left,
      named: None,
      spread: false,
    }];
    self.apply_call(right, right, &arg_refs, &[])
  }

  fn infer_call(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    args: &[CallArg],
    type_args: &[HirTypeId],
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
    self.apply_call(call_id, callee, &arg_refs, type_args)
  }

  fn apply_call(
    &mut self,
    call_id: ExprId,
    callee: ExprId,
    arg_refs: &[ArgRef],
    type_args: &[HirTypeId],
  ) -> Type {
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
    // A turbofish pins a generic function's type arguments instead of
    // inferring them from the arguments.
    if !type_args.is_empty()
      && let Some(result) = self.apply_turbofish(call_id, callee, arg_refs, type_args)
    {
      return result;
    }
    // A member callee: infer the receiver once. A built-in collection
    // member (the spec table) applies leniently — JavaScript's
    // optional trailing arguments may simply be absent.
    if let Some(Expr::Member { object, name }) = self.body.exprs.get(callee.index()).cloned() {
      let object_ty = self.infer(object, None);
      if let Some(fn_ty) = self.member_function_type(&object_ty, &name) {
        self.expr_types.insert(callee, fn_ty.clone());
        return self.apply_builtin_member(&fn_ty, arg_refs);
      }
      let member_ty = self.member_result(&object_ty, &name);
      self.expr_types.insert(callee, member_ty.clone());
      return self.apply_function(call_id, callee, &member_ty, arg_refs);
    }
    // A pipe reuses this with the left value already inferred; a plain
    // call infers the callee here.
    let callee_ty = self.infer(callee, None);
    self.apply_function(call_id, callee, &callee_ty, arg_refs)
  }

  /// Applies a built-in collection member's function type: arguments
  /// are checked positionally when a parameter type is known, extra
  /// arguments are inferred unchecked, and missing trailing
  /// (optional in JavaScript) arguments are not an error.
  fn apply_builtin_member(&mut self, fn_ty: &Type, arg_refs: &[ArgRef]) -> Type {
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
    (*ret).clone()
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
    let (sig, same_file_item) = self.resolve_callee_signature(&segments)?;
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
    let inferred_ret = same_file_item.and_then(|item| {
      if sig.return_type.is_some() {
        None
      } else {
        fn_return_type(self.db, self.package, self.file, item).filter(|ret| !contains_unknown(ret))
      }
    });
    let fn_ty = self.instantiate_signature(&sig, inferred_ret.as_ref(), Some(&given));
    self.expr_types.insert(callee, fn_ty.clone());
    Some(self.apply_function(call_id, callee, &fn_ty, arg_refs))
  }

  /// The signature a plain callee path names: a same-module function
  /// (with its item, for inferred returns), an imported function, or a
  /// namespace-qualified imported function. A locally bound name
  /// shadows all of these and resolves to `None`.
  fn resolve_callee_signature(
    &self,
    segments: &[String],
  ) -> Option<(crate::signatures::FnSignature, Option<ItemId>)> {
    let first = segments.first()?;
    if self.scopes.iter().any(|scope| scope.contains_key(first)) {
      return None;
    }
    match segments {
      [name] => {
        for item in &self.tree.items {
          if let Item::Function(fn_item) = item
            && fn_item.name == *name
          {
            let sig = item_signature(self.db, self.package, self.file, fn_item.id);
            return Some((sig, Some(fn_item.id)));
          }
        }
        self.imported_signature(name).map(|sig| (sig, None))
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
          {
            let sig = item_signature(self.db, self.package, origin_file, fn_item.id);
            let same_file = (origin_file == self.file).then_some(fn_item.id);
            return Some((sig, same_file));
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
    if left_pruned == right_pruned {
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
